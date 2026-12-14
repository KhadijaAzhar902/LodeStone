//! Lodestone's HTTP server: REST API, replication to followers, and a sharding router.

pub mod api;
pub mod cluster;
pub mod config;
pub mod error;
pub mod metrics;
pub mod replication;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use axum::Router;
use lodestone_core::{Engine, EngineOptions, Fsync};

use crate::api::AppState;
use crate::config::{Config, Role};

/// A built application and, for data nodes, its engine (to flush on shutdown).
pub struct App {
    pub router: Router,
    pub engine: Option<Arc<Engine>>,
}

/// Opens the data directory, starts background tasks and builds the routes for the configured role.
pub async fn build(cfg: &Config) -> Result<App, Box<dyn std::error::Error + Send + Sync>> {
    if let Role::Router { shards } = &cfg.role {
        tracing::info!(shards = shards.len(), "starting as a router");
        let state = Arc::new(cluster::ClusterState::new(shards.clone(), cfg.api_key.clone()));
        return Ok(App { router: cluster::router(state, cfg.max_body_bytes), engine: None });
    }

    let (dir, fsync) = (cfg.data_dir.clone(), cfg.fsync);
    let engine =
        Arc::new(tokio::task::spawn_blocking(move || Engine::open(&dir, EngineOptions { fsync })).await??);
    let leader = match &cfg.role {
        Role::Follower { leader } => Some(leader.clone()),
        _ => None,
    };
    let state = Arc::new(AppState {
        engine: engine.clone(),
        metrics: Default::default(),
        api_key: cfg.api_key.clone(),
        ready: AtomicBool::new(leader.is_none()),
        leader: leader.clone(),
    });

    if fsync == Fsync::Periodic {
        tokio::spawn(flush_periodically(engine.clone(), cfg.fsync_interval));
    }
    tokio::spawn(snapshot_when_large(engine.clone(), cfg.snapshot_wal_bytes));
    if let Some(leader) = leader {
        tracing::info!(%leader, "starting as a follower");
        tokio::spawn(replication::Follower::new(state.clone(), leader).run(cfg.replication_interval));
    }
    Ok(App { router: api::router(state, cfg.max_body_bytes), engine: Some(engine) })
}

async fn flush_periodically(engine: Arc<Engine>, every: Duration) {
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        let e = engine.clone();
        match tokio::task::spawn_blocking(move || e.sync_all()).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::error!(error = %err, "fsync of the write-ahead log failed"),
            Err(err) => tracing::error!(error = %err, "fsync task panicked"),
        }
    }
}

/// Snapshots a collection once its log passes `limit` bytes, which bounds restart time.
async fn snapshot_when_large(engine: Arc<Engine>, limit: u64) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tick.tick().await;
        for c in engine.list() {
            if c.wal_bytes() < limit {
                continue;
            }
            match tokio::task::spawn_blocking(move || c.snapshot()).await {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => tracing::error!(error = %err, "automatic snapshot failed"),
                Err(err) => tracing::error!(error = %err, "snapshot task panicked"),
            }
        }
    }
}
