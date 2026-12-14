mod common;

use common::{Api, Node, eventually, ids, point};
use reqwest::Method;
use serde_json::{Value, json};

async fn seq(api: &Api, name: &str) -> Option<u64> {
    let (status, v) = api.get(&format!("/v1/collections/{name}")).await;
    (status == 200).then(|| v["seq"].as_u64().unwrap())
}

async fn upsert(api: &Api, range: std::ops::Range<u64>) {
    let points: Vec<Value> = range.map(|i| point(i, 8)).collect();
    api.ok(Method::PUT, "/v1/collections/docs/points", Some(json!({ "points": points }))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn follower_mirrors_the_leader() {
    let dir = tempfile::tempdir().unwrap();
    let leader_node = Node::start(dir.path(), "leader", &[]).await;
    let follower_env = [
        ("LODESTONE_ROLE", "follower"),
        ("LODESTONE_LEADER_URL", leader_node.url.as_str()),
        ("LODESTONE_REPLICATION_INTERVAL_MS", "50"),
    ];
    let mut follower_node = Node::start(dir.path(), "follower", &follower_env).await;
    let (leader, follower) = (Api::new(&leader_node.url), Api::new(&follower_node.url));

    leader
        .ok(
            Method::PUT,
            "/v1/collections/docs",
            Some(json!({ "dim": 8, "metric": "cosine", "text_field": "text" })),
        )
        .await;
    for start in (0..500).step_by(100) {
        upsert(&leader, start..start + 100).await;
    }
    leader.post("/v1/collections/docs/points/delete", json!({ "ids": [1, 2, 3] })).await;
    let target = seq(&leader, "docs").await;
    eventually("follower catches up", || async { seq(&follower, "docs").await == target }).await;
    assert_eq!(follower.get("/readyz").await.0, 200);

    // Same log, same index: identical answers.
    for q in [5u64, 77, 321] {
        let body = json!({ "vector": point(q, 8)["vector"], "k": 10 });
        let a = leader.post("/v1/collections/docs/search", body.clone()).await.1;
        let b = follower.post("/v1/collections/docs/search", body).await.1;
        assert_eq!(ids(&a), ids(&b));
    }
    let text =
        follower.post("/v1/collections/docs/search/text", json!({ "query": "number 77", "k": 1 })).await.1;
    assert_eq!(ids(&text), [77]);

    // Followers refuse writes and say where to send them.
    let (status, v) = follower.put("/v1/collections/docs/points", json!({ "points": [point(9, 8)] })).await;
    assert_eq!(status, 409);
    assert_eq!(v["error"]["code"], "read_only");
    assert!(v["error"]["message"].as_str().unwrap().contains(&leader_node.url));

    // While the follower is down the leader snapshots, dropping the records it would need:
    // on restart the follower downloads a snapshot and continues from there.
    follower_node.kill();
    upsert(&leader, 500..600).await;
    leader.ok(Method::POST, "/v1/collections/docs/snapshot", Some(json!({}))).await;
    upsert(&leader, 600..650).await;
    follower_node.restart().await;
    let target = seq(&leader, "docs").await;
    eventually("follower recovers from a snapshot", || async { seq(&follower, "docs").await == target })
        .await;
    let points = |v: Value| v["points"].as_u64();
    assert_eq!(points(follower.get("/v1/collections/docs").await.1), Some(647));

    // Catalog changes propagate.
    leader.ok(Method::PUT, "/v1/collections/other", Some(json!({ "dim": 2, "metric": "l2" }))).await;
    leader.ok(Method::DELETE, "/v1/collections/docs", None).await;
    eventually("drop and create propagate", || async {
        follower.get("/v1/collections/docs").await.0 == 404
            && follower.get("/v1/collections/other").await.0 == 200
    })
    .await;

    let metrics = reqwest::get(format!("{}/metrics", follower_node.url)).await.unwrap().text().await.unwrap();
    assert!(metrics.contains("lodestone_replication_lag_records"));
}
