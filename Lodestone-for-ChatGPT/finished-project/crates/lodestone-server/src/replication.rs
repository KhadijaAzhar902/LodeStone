//! Follower side of replication.
//!
//! A follower polls its leader: it mirrors the list of collections, then asks each collection's
//! log for the records after its own sequence number and applies them unchanged, so both nodes
//! hold the same log. When the leader no longer has those records (a snapshot replaced them),
//! or the leader's sequence is behind the follower's (the collection was recreated), the follower
//! downloads a full snapshot instead. Replication is asynchronous: a follower answers reads with
//! data that may be a few hundred milliseconds old.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use lodestone_core::CollectionConfig;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::api::{AppState, SEQ_HEADER};

#[derive(Deserialize)]
struct Catalog {
    collections: Vec<CatalogEntry>,
}

#[derive(Deserialize)]
struct CatalogEntry {
    name: String,
    config: CollectionConfig,
}

pub struct Follower {
    state: Arc<AppState>,
    leader: String,
    client: reqwest::Client,
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

impl Follower {
    pub fn new(state: Arc<AppState>, leader: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("HTTP client");
        Self { state, leader, client }
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        let req = self.client.get(format!("{}{path}", self.leader));
        match &self.state.api_key {
            Some(key) => req.bearer_auth(key),
            None => req,
        }
    }

    /// Replicates forever, every `interval`, backing off while the leader is unreachable.
    pub async fn run(self, interval: Duration) {
        let mut delay = interval;
        loop {
            match self.sync_once().await {
                Ok(()) => {
                    if !self.state.ready.swap(true, Ordering::AcqRel) {
                        tracing::info!(leader = %self.leader, "caught up with the leader");
                    }
                    delay = interval;
                }
                Err(e) => {
                    self.state.metrics.replication_error();
                    tracing::warn!(leader = %self.leader, error = %e, "replication round failed");
                    delay = (delay * 2).min(Duration::from_secs(5));
                }
            }
            tokio::time::sleep(delay).await;
        }
    }

    pub async fn sync_once(&self) -> Result<(), BoxError> {
        let resp = self.get("/internal/catalog").send().await?.error_for_status()?;
        let catalog: Catalog = resp.json().await?;
        let wanted: HashMap<&str, &CollectionConfig> =
            catalog.collections.iter().map(|c| (c.name.as_str(), &c.config)).collect();
        let engine = self.state.engine.clone();
        for local in engine.list() {
            let keep = wanted.get(local.name()).is_some_and(|cfg| **cfg == local.config());
            if !keep {
                let (e, name) = (engine.clone(), local.name().to_string());
                tracing::info!(collection = %name, "dropping a collection the leader no longer has");
                tokio::task::spawn_blocking(move || e.drop_collection(&name)).await??;
            }
        }
        for entry in &catalog.collections {
            if engine.get(&entry.name).is_err() {
                let (e, name, cfg) = (engine.clone(), entry.name.clone(), entry.config.clone());
                tracing::info!(collection = %name, "creating a collection from the leader");
                tokio::task::spawn_blocking(move || e.create(&name, cfg)).await??;
            }
            self.sync_collection(&entry.name).await?;
        }
        Ok(())
    }

    async fn sync_collection(&self, name: &str) -> Result<(), BoxError> {
        let coll = self.state.engine.get(name)?;
        loop {
            let after = coll.seq();
            let resp = self.get(&format!("/internal/collections/{name}/wal?after={after}")).send().await?;
            if resp.status() == StatusCode::GONE {
                self.install_snapshot(name).await?;
                continue;
            }
            let resp = resp.error_for_status()?;
            let leader_seq: u64 = resp
                .headers()
                .get(SEQ_HEADER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok())
                .ok_or("leader response has no sequence header")?;
            if leader_seq < after {
                tracing::warn!(
                    collection = name,
                    leader_seq,
                    local_seq = after,
                    "leader is behind; starting over"
                );
                self.install_snapshot(name).await?;
                continue;
            }
            let frames = resp.bytes().await?;
            let seq = if frames.is_empty() {
                after
            } else {
                let c = coll.clone();
                tokio::task::spawn_blocking(move || c.apply_frames(&frames)).await??
            };
            self.state.metrics.set_lag(name, leader_seq.saturating_sub(seq));
            if seq >= leader_seq {
                return Ok(());
            }
            if seq == after {
                return Err(format!("no progress replicating {name} at sequence {seq}").into());
            }
        }
    }

    async fn install_snapshot(&self, name: &str) -> Result<(), BoxError> {
        tracing::info!(collection = name, "downloading a snapshot from the leader");
        let bytes = self
            .get(&format!("/internal/collections/{name}/snapshot"))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let coll = self.state.engine.get(name)?;
        tokio::task::spawn_blocking(move || coll.install_snapshot(&bytes)).await??;
        Ok(())
    }
}
