mod common;

use common::{Api, Node, ids, point};
use reqwest::Method;
use serde_json::{Value, json};

fn l2(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

fn vector(id: u64) -> Vec<f64> {
    point(id, 4)["vector"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn router_spreads_points_and_merges_results() {
    let dir = tempfile::tempdir().unwrap();
    let s1 = Node::start(dir.path(), "s1", &[]).await;
    let mut s2 = Node::start(dir.path(), "s2", &[]).await;
    let shards = format!("{},{}", s1.url, s2.url);
    let router_node =
        Node::start(dir.path(), "router", &[("LODESTONE_ROLE", "router"), ("LODESTONE_SHARDS", &shards)])
            .await;
    let router = Api::new(&router_node.url);

    let (status, v) =
        router.put("/v1/collections/c", json!({ "dim": 4, "metric": "l2", "text_field": "text" })).await;
    assert_eq!(status, 201, "{v}");
    let points: Vec<Value> = (0..400).map(|i| point(i, 4)).collect();
    let v = router.ok(Method::PUT, "/v1/collections/c/points", Some(json!({ "points": points }))).await;
    assert_eq!(v["upserted"], 400);

    let info = router.get("/v1/collections/c").await.1;
    assert_eq!(info["points"], 400);
    let on_shard = |a: Value| a["points"].as_u64().unwrap();
    let (n1, n2) = (
        on_shard(Api::new(&s1.url).get("/v1/collections/c").await.1),
        on_shard(Api::new(&s2.url).get("/v1/collections/c").await.1),
    );
    assert_eq!(n1 + n2, 400);
    assert!(n1 > 150 && n2 > 150, "uneven spread: {n1} / {n2}");

    // Merged exact search equals brute force over all points.
    let q = vector(1234);
    let mut expected: Vec<(f64, u64)> = (0..400).map(|i| (l2(&q, &vector(i)), i)).collect();
    expected.sort_by(|a, b| a.0.total_cmp(&b.0));
    let expected: Vec<u64> = expected.iter().take(10).map(|(_, i)| *i).collect();
    let got = router.post("/v1/collections/c/search", json!({ "vector": q, "k": 10, "exact": true })).await.1;
    assert_eq!(ids(&got), expected);
    let approx = router.post("/v1/collections/c/search", json!({ "vector": q, "k": 10 })).await.1;
    assert_eq!(ids(&approx), expected);

    let text = router.post("/v1/collections/c/search/text", json!({ "query": "number 42", "k": 3 })).await.1;
    assert_eq!(ids(&text)[0], 42);
    let hybrid = router
        .post(
            "/v1/collections/c/search/hybrid",
            json!({ "vector": vector(42), "query": "number 42", "k": 3, "with_payload": true }),
        )
        .await
        .1;
    assert_eq!(ids(&hybrid)[0], 42);
    assert_eq!(hybrid["hits"][0]["payload"]["group"], 2);

    assert_eq!(router.get("/v1/collections/c/points/123").await.1["id"], 123);
    let del = router.post("/v1/collections/c/points/delete", json!({ "ids": [1, 2, 3, 9999] })).await.1;
    assert_eq!(del["deleted"], 3);
    assert_eq!(router.get("/v1/collections/c").await.1["points"], 397);
    assert_eq!(router.get("/v1/collections").await.1["collections"][0]["points"], 397);

    // A shard down: readiness fails and requests report which shard.
    assert_eq!(router.get("/readyz").await.0, 200);
    s2.kill();
    let (status, v) = router.post("/v1/collections/c/search", json!({ "vector": q, "k": 3 })).await;
    assert_eq!(status, 502, "{v}");
    assert_eq!(v["error"]["code"], "shard_unavailable");
    assert_eq!(router.get("/readyz").await.0, 503);
}
