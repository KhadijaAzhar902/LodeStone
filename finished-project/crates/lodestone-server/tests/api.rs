mod common;

use common::{Api, Node, ids, point};
use reqwest::Method;
use serde_json::{Value, json};

const DIM: usize = 8;

async fn setup(api: &Api) {
    let (s, v) = api
        .put("/v1/collections/docs", json!({ "dim": DIM, "metric": "cosine", "text_field": "text" }))
        .await;
    assert_eq!(s, 201, "{v}");
    let points: Vec<Value> = (0..300).map(|i| point(i, DIM)).collect();
    let v = api.ok(Method::PUT, "/v1/collections/docs/points", Some(json!({ "points": points }))).await;
    assert_eq!(v["upserted"], 300);
}

#[tokio::test]
async fn full_lifecycle_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let mut node = Node::start(dir.path(), "n", &[]).await;
    let api = Api::new(&node.url);
    setup(&api).await;

    // Search: the point itself comes first, and the index agrees with an exact scan.
    let query = point(42, DIM)["vector"].clone();
    let approx = api.post("/v1/collections/docs/search", json!({ "vector": query, "k": 5 })).await.1;
    assert_eq!(ids(&approx)[0], 42);
    let exact =
        api.post("/v1/collections/docs/search", json!({ "vector": query, "k": 5, "exact": true })).await.1;
    assert_eq!(ids(&approx), ids(&exact));

    // Filters, payloads and vectors in results.
    let body = json!({ "vector": query, "k": 10, "with_payload": true, "with_vector": true,
                       "filter": { "must": [{ "key": "group", "match": 1 }] } });
    let hits = api.post("/v1/collections/docs/search", body).await.1;
    for h in hits["hits"].as_array().unwrap() {
        assert_eq!(h["payload"]["group"], 1);
        assert_eq!(h["vector"].as_array().unwrap().len(), DIM);
    }

    // Keyword and hybrid search.
    let text = api.post("/v1/collections/docs/search/text", json!({ "query": "number 42", "k": 3 })).await.1;
    assert_eq!(ids(&text)[0], 42);
    let hybrid = api
        .post("/v1/collections/docs/search/hybrid", json!({ "vector": query, "query": "number 42", "k": 3 }))
        .await
        .1;
    assert_eq!(ids(&hybrid)[0], 42);

    // Points: get, update, delete.
    assert_eq!(api.get("/v1/collections/docs/points/7").await.1["payload"]["group"], 3);
    let mut updated = point(7, DIM);
    updated["payload"]["group"] = json!(99);
    api.ok(Method::PUT, "/v1/collections/docs/points", Some(json!({ "points": [updated] }))).await;
    assert_eq!(api.get("/v1/collections/docs/points/7").await.1["payload"]["group"], 99);
    let del = api.post("/v1/collections/docs/points/delete", json!({ "ids": [7, 8, 100000] })).await.1;
    assert_eq!(del["deleted"], 2);
    assert_eq!(api.get("/v1/collections/docs/points/7").await.0, 404);

    let info = api.get("/v1/collections/docs").await.1;
    assert_eq!(info["points"], 298);
    assert_eq!(info["deleted"], 3);
    let list = api.get("/v1/collections").await.1;
    assert_eq!(list["collections"][0]["name"], "docs");

    // Maintenance.
    let opt = api.post("/v1/collections/docs/optimize", json!({})).await.1;
    assert_eq!(opt["deleted"], 0);
    assert_eq!(api.get("/v1/collections/docs").await.1["wal_bytes"], 0);

    // Everything is still there after a restart, and new writes land after the snapshot.
    api.ok(Method::PUT, "/v1/collections/docs/points", Some(json!({ "points": [point(500, DIM)] }))).await;
    node.restart().await;
    let info = api.get("/v1/collections/docs").await.1;
    assert_eq!(info["points"], 299);
    assert_eq!(api.get("/v1/collections/docs/points/500").await.0, 200);
    let again = api.post("/v1/collections/docs/search", json!({ "vector": query, "k": 5 })).await.1;
    assert_eq!(ids(&again)[0], 42);

    // Metrics.
    let metrics = reqwest::get(format!("{}/metrics", node.url)).await.unwrap().text().await.unwrap();
    assert!(metrics.contains("lodestone_collection_points{collection=\"docs\"} 299"), "{metrics}");

    assert_eq!(api.delete("/v1/collections/docs").await.0, 200);
    assert_eq!(api.get("/v1/collections/docs").await.0, 404);
}

#[tokio::test]
async fn errors_are_reported_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let node = Node::start(dir.path(), "n", &[]).await;
    let api = Api::new(&node.url);
    setup(&api).await;

    let cases: Vec<(u16, &str, Method, &str, Option<Value>)> = vec![
        (
            409,
            "collection_exists",
            Method::PUT,
            "/v1/collections/docs",
            Some(json!({ "dim": 8, "metric": "l2" })),
        ),
        (
            400,
            "invalid_request",
            Method::PUT,
            "/v1/collections/bad%20name",
            Some(json!({ "dim": 8, "metric": "l2" })),
        ),
        (
            422,
            "invalid_json",
            Method::PUT,
            "/v1/collections/x",
            Some(json!({ "dim": 8, "metric": "manhattan" })),
        ),
        (
            404,
            "collection_not_found",
            Method::POST,
            "/v1/collections/nope/search",
            Some(json!({ "vector": [1.0] })),
        ),
        (
            400,
            "invalid_request",
            Method::POST,
            "/v1/collections/docs/search",
            Some(json!({ "vector": [1.0, 2.0] })),
        ),
        (
            400,
            "invalid_filter",
            Method::POST,
            "/v1/collections/docs/search",
            Some(json!({ "vector": vec![1.0; 8], "filter": { "must": [{ "key": "a" }] } })),
        ),
        (
            400,
            "invalid_request",
            Method::PUT,
            "/v1/collections/docs/points",
            Some(json!({ "points": [{ "id": 1, "vector": vec![0.0; 8] }] })),
        ),
        (400, "invalid_request", Method::GET, "/v1/collections/docs/points/abc", None),
    ];
    for (status, code, method, path, body) in cases {
        let (s, v) = api.call(method, path, body).await;
        assert_eq!(s, status, "{path}: {v}");
        assert_eq!(v["error"]["code"], code, "{path}: {v}");
        assert!(v["error"]["message"].as_str().is_some_and(|m| !m.is_empty()));
    }
    let resp = api
        .client
        .put(format!("{}/v1/collections/docs/points", node.url))
        .header("content-type", "application/json")
        .body("{not json")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
}

#[tokio::test]
async fn api_key_protects_everything_but_health_and_metrics() {
    let dir = tempfile::tempdir().unwrap();
    let node = Node::start(dir.path(), "n", &[("LODESTONE_API_KEY", "s3cret")]).await;
    assert_eq!(Api::new(&node.url).get("/v1/collections").await.0, 401);
    assert_eq!(Api::with_key(&node.url, "wrong").get("/v1/collections").await.0, 401);
    assert_eq!(Api::with_key(&node.url, "s3cret").get("/v1/collections").await.0, 200);
    assert_eq!(Api::new(&node.url).get("/internal/catalog").await.0, 401);
    assert_eq!(Api::new(&node.url).get("/healthz").await.0, 200);
    assert_eq!(Api::new(&node.url).get("/readyz").await.0, 200);
}
