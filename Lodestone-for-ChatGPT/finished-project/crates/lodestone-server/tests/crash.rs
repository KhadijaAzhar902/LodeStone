//! Hard-kills the server while clients are writing, restarts it, and checks that every write the
//! server acknowledged is still there.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Api, Node, point};
use reqwest::Method;
use serde_json::json;

async fn writes_survive_kills(fsync: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut node = Node::start(dir.path(), "n", &[("LODESTONE_FSYNC", fsync)]).await;
    let api = Api::new(&node.url);
    api.ok(Method::PUT, "/v1/collections/c", Some(json!({ "dim": 4, "metric": "l2" }))).await;

    let next = Arc::new(AtomicU64::new(0));
    let acked = Arc::new(Mutex::new(Vec::new()));
    for round in 0..3 {
        let writers: Vec<_> = (0..8)
            .map(|_| {
                let (api, next, acked) = (api.clone(), next.clone(), acked.clone());
                tokio::spawn(async move {
                    loop {
                        let id = next.fetch_add(1, Ordering::Relaxed);
                        let body = json!({ "points": [point(id, 4)] });
                        let resp = api
                            .client
                            .put(format!("{}/v1/collections/c/points", api.base))
                            .json(&body)
                            .timeout(Duration::from_secs(5))
                            .send()
                            .await;
                        match resp {
                            Ok(r) if r.status().is_success() => acked.lock().unwrap().push(id),
                            _ => break, // the server is gone
                        }
                    }
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(700)).await;
        node.kill();
        for w in writers {
            w.await.unwrap();
        }
        node.restart().await;

        let acked = acked.lock().unwrap().clone();
        assert!(acked.len() > 50, "round {round}: only {} writes acknowledged", acked.len());
        let info = api.get("/v1/collections/c").await.1;
        assert!(info["points"].as_u64().unwrap() >= acked.len() as u64, "round {round}: {info}");
        for id in &acked {
            let (status, _) = api.get(&format!("/v1/collections/c/points/{id}")).await;
            assert_eq!(status, 200, "round {round}: acknowledged point {id} is missing after the crash");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acknowledged_writes_survive_hard_kills_with_fsync_always() {
    writes_survive_kills("always").await;
}

/// Periodic fsync only risks writes on power loss; a killed process loses nothing, because
/// every write reached the operating system before it was acknowledged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acknowledged_writes_survive_hard_kills_with_fsync_periodic() {
    writes_survive_kills("periodic").await;
}
