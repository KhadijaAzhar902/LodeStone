//! Router: one endpoint in front of several shards.
//!
//! Each point lives on exactly one shard, chosen by a hash of its id, so writes and point
//! lookups go to one shard. Searches go to every shard in parallel and the router keeps the best
//! `k` results. Collection settings are sent to all shards. Each shard is a normal leader (with
//! its own followers if wanted) and does not know it is part of a cluster.
//!
//! Keyword scores are computed per shard, so BM25 statistics are per shard too; with points
//! spread by hash the shards' statistics are close and the merged ranking is a good approximation.
//! Hybrid search fuses the merged vector and keyword lists here, not per shard.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::api::{MAX_BATCH, bearer, same_key};
use crate::error::{ApiError, JsonBody};
use crate::metrics::Metrics;

pub struct ClusterState {
    shards: Vec<String>,
    client: reqwest::Client,
    api_key: Option<String>,
    metrics: Metrics,
}

type Shared = State<Arc<ClusterState>>;

/// The shard holding point `id` (splitmix64, so sequential ids spread evenly).
pub fn shard_of(id: u64, shards: usize) -> usize {
    let mut z = id.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z % shards as u64) as usize
}

impl ClusterState {
    pub fn new(shards: Vec<String>, api_key: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("HTTP client");
        Self { shards, client, api_key, metrics: Metrics::default() }
    }

    /// Sends one request to one shard; shard errors keep their status and message.
    async fn call(
        &self,
        shard: usize,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ApiError> {
        let url = format!("{}{path}", self.shards[shard]);
        let mut req = self.client.request(method, &url);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req.send().await.map_err(|e| {
            ApiError::new(StatusCode::BAD_GATEWAY, "shard_unavailable", format!("shard {shard} ({url}): {e}"))
        })?;
        let status = resp.status();
        let value: Value = resp.json().await.map_err(|e| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "shard_unavailable",
                format!("shard {shard}: unreadable answer: {e}"),
            )
        })?;
        if status.is_success() {
            return Ok(value);
        }
        let message = value["error"]["message"].as_str().unwrap_or("request failed");
        let status = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        Err(ApiError::new(status, "shard_error", format!("shard {shard}: {message}")))
    }

    /// Sends the same request to every shard at once.
    async fn all(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Vec<Value>, ApiError> {
        let calls = (0..self.shards.len()).map(|i| self.call(i, method.clone(), path, body));
        futures_join_all(calls).await.into_iter().collect()
    }
}

/// Polls futures concurrently on the current task (avoids a dependency for `join_all`).
async fn futures_join_all<F: std::future::Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut set = Vec::new();
    for f in futures {
        set.push(Box::pin(f));
    }
    let mut out: Vec<Option<F::Output>> = (0..set.len()).map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (i, f) in set.iter_mut().enumerate() {
            if out[i].is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => out[i] = Some(v),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    out.into_iter().map(|v| v.expect("every future finished")).collect()
}

pub fn router(state: Arc<ClusterState>, max_body_bytes: usize) -> Router {
    let v1 = Router::new()
        .route("/v1/collections", get(list_collections))
        .route("/v1/collections/{name}", put(create_collection).get(collection_info).delete(drop_collection))
        .route("/v1/collections/{name}/points", put(upsert))
        .route("/v1/collections/{name}/points/delete", post(delete_points))
        .route("/v1/collections/{name}/points/{id}", get(get_point))
        .route("/v1/collections/{name}/search", post(search))
        .route("/v1/collections/{name}/search/text", post(text_search))
        .route("/v1/collections/{name}/search/hybrid", post(hybrid_search))
        .route("/v1/collections/{name}/snapshot", post(broadcast_post))
        .route("/v1/collections/{name}/optimize", post(broadcast_post))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_key));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .merge(v1)
        .route_layer(middleware::from_fn_with_state(state.clone(), track))
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .with_state(state)
}

async fn track(State(s): Shared, req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>().map(|p| p.as_str().to_string());
    let started = Instant::now();
    let resp = next.run(req).await;
    if let Some(route) = route {
        s.metrics.observe(&route, resp.status().as_u16(), started.elapsed());
    }
    resp
}

async fn require_key(State(s): Shared, req: Request, next: Next) -> Response {
    if let Some(key) = &s.api_key {
        if !bearer(req.headers()).is_some_and(|got| same_key(got, key)) {
            return ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "missing or wrong API key")
                .into_response();
        }
    }
    next.run(req).await
}

/// Ready when every shard answers its own readiness check.
async fn readyz(State(s): Shared) -> Response {
    let checks = (0..s.shards.len()).map(|i| {
        let url = format!("{}/readyz", s.shards[i]);
        let client = s.client.clone();
        async move { client.get(url).send().await.is_ok_and(|r| r.status().is_success()) }
    });
    let ok = futures_join_all(checks).await;
    let body = json!({ "ready": ok.iter().all(|b| *b), "role": "router", "shards_ready": ok });
    let status = if ok.iter().all(|b| *b) { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (status, Json(body)).into_response()
}

async fn metrics(State(s): Shared) -> Response {
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], s.metrics.render(&[], false)).into_response()
}

async fn list_collections(State(s): Shared) -> Result<Json<Value>, ApiError> {
    let answers = s.all(Method::GET, "/v1/collections", None).await?;
    let mut merged: Vec<Value> = answers[0]["collections"].as_array().cloned().unwrap_or_default();
    for c in &mut merged {
        let name = c["name"].clone();
        let total: u64 = answers
            .iter()
            .flat_map(|a| a["collections"].as_array().into_iter().flatten())
            .filter(|x| x["name"] == name)
            .filter_map(|x| x["points"].as_u64())
            .sum();
        c["points"] = json!(total);
    }
    Ok(Json(json!({ "collections": merged })))
}

async fn create_collection(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(config): JsonBody<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let answers = s.all(Method::PUT, &format!("/v1/collections/{name}"), Some(&config)).await?;
    Ok((StatusCode::CREATED, Json(answers[0].clone())))
}

async fn collection_info(State(s): Shared, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    let answers = s.all(Method::GET, &format!("/v1/collections/{name}"), None).await?;
    let sum = |field: &str| answers.iter().filter_map(|a| a[field].as_u64()).sum::<u64>();
    Ok(Json(json!({
        "name": name,
        "points": sum("points"),
        "deleted": sum("deleted"),
        "text_documents": sum("text_documents"),
        "config": answers[0]["config"],
        "shards": answers,
    })))
}

async fn drop_collection(State(s): Shared, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    s.all(Method::DELETE, &format!("/v1/collections/{name}"), None).await?;
    Ok(Json(json!({ "dropped": name })))
}

async fn broadcast_post(State(s): Shared, req: Request) -> Result<Json<Value>, ApiError> {
    let path = req.uri().path().to_string();
    let answers = s.all(Method::POST, &path, None).await?;
    Ok(Json(json!({ "shards": answers })))
}

async fn upsert(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<Value>,
) -> Result<Json<Value>, ApiError> {
    let points =
        body["points"].as_array().ok_or_else(|| ApiError::bad_request("expected {\"points\": [...]}"))?;
    if points.len() > MAX_BATCH {
        return Err(ApiError::bad_request(format!("send at most {MAX_BATCH} points per request")));
    }
    let mut parts: Vec<Vec<Value>> = vec![Vec::new(); s.shards.len()];
    for p in points {
        let id = p["id"].as_u64().ok_or_else(|| ApiError::bad_request("every point needs a numeric id"))?;
        parts[shard_of(id, s.shards.len())].push(p.clone());
    }
    let path = format!("/v1/collections/{name}/points");
    let calls = parts.into_iter().enumerate().filter(|(_, p)| !p.is_empty()).map(|(i, p)| {
        let s = s.clone();
        let path = path.clone();
        async move { s.call(i, Method::PUT, &path, Some(&json!({ "points": p }))).await }
    });
    let answers: Vec<Value> = futures_join_all(calls).await.into_iter().collect::<Result<_, _>>()?;
    let upserted: u64 = answers.iter().filter_map(|a| a["upserted"].as_u64()).sum();
    Ok(Json(json!({ "upserted": upserted })))
}

async fn delete_points(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<Value>,
) -> Result<Json<Value>, ApiError> {
    let ids = body["ids"]
        .as_array()
        .and_then(|a| a.iter().map(Value::as_u64).collect::<Option<Vec<u64>>>())
        .ok_or_else(|| ApiError::bad_request("expected {\"ids\": [numbers]}"))?;
    let mut parts: Vec<Vec<u64>> = vec![Vec::new(); s.shards.len()];
    for id in ids {
        parts[shard_of(id, s.shards.len())].push(id);
    }
    let path = format!("/v1/collections/{name}/points/delete");
    let calls = parts.into_iter().enumerate().filter(|(_, p)| !p.is_empty()).map(|(i, p)| {
        let s = s.clone();
        let path = path.clone();
        async move { s.call(i, Method::POST, &path, Some(&json!({ "ids": p }))).await }
    });
    let answers: Vec<Value> = futures_join_all(calls).await.into_iter().collect::<Result<_, _>>()?;
    let deleted: u64 = answers.iter().filter_map(|a| a["deleted"].as_u64()).sum();
    Ok(Json(json!({ "deleted": deleted })))
}

async fn get_point(
    State(s): Shared,
    Path((name, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let n: u64 = id.parse().map_err(|_| ApiError::bad_request(format!("{id:?} is not a point id")))?;
    let shard = shard_of(n, s.shards.len());
    Ok(Json(s.call(shard, Method::GET, &format!("/v1/collections/{name}/points/{n}"), None).await?))
}

/// Best `k` hits over all shards' answers, highest score first.
fn merge_hits(answers: &[Value], k: usize) -> Vec<Value> {
    let mut hits: Vec<Value> =
        answers.iter().flat_map(|a| a["hits"].as_array().cloned().unwrap_or_default()).collect();
    hits.sort_by(|a, b| {
        let (x, y) = (a["score"].as_f64().unwrap_or(f64::MIN), b["score"].as_f64().unwrap_or(f64::MIN));
        y.total_cmp(&x).then(a["id"].as_u64().cmp(&b["id"].as_u64()))
    });
    hits.truncate(k);
    hits
}

fn requested_k(body: &Value) -> usize {
    body["k"].as_u64().map_or(10, |k| k as usize)
}

async fn fan_out(s: &ClusterState, path: &str, body: &Value) -> Result<Vec<Value>, ApiError> {
    let started = Instant::now();
    let answers = s.all(Method::POST, path, Some(body)).await?;
    let hits = merge_hits(&answers, requested_k(body));
    Ok(vec![json!({ "hits": hits, "took_ms": started.elapsed().as_secs_f64() * 1000.0 })])
}

async fn search(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<Value>,
) -> Result<Json<Value>, ApiError> {
    let mut out = fan_out(&s, &format!("/v1/collections/{name}/search"), &body).await?;
    Ok(Json(out.remove(0)))
}

async fn text_search(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<Value>,
) -> Result<Json<Value>, ApiError> {
    let mut out = fan_out(&s, &format!("/v1/collections/{name}/search/text"), &body).await?;
    Ok(Json(out.remove(0)))
}

/// Reciprocal rank fusion over the merged vector and keyword rankings.
fn fuse(lists: &[&[Value]], k: usize) -> Vec<Value> {
    let mut scores: HashMap<u64, (f64, Value)> = HashMap::new();
    for list in lists {
        for (rank, hit) in list.iter().enumerate() {
            let Some(id) = hit["id"].as_u64() else { continue };
            let entry = scores.entry(id).or_insert_with(|| (0.0, hit.clone()));
            entry.0 += 1.0 / (60.0 + rank as f64 + 1.0);
        }
    }
    let mut fused: Vec<(u64, f64, Value)> = scores.into_iter().map(|(id, (s, h))| (id, s, h)).collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    fused
        .into_iter()
        .take(k)
        .map(|(id, score, hit)| {
            let mut h = json!({ "id": id, "score": score });
            if let Some(p) = hit.get("payload") {
                h["payload"] = p.clone();
            }
            h
        })
        .collect()
}

async fn hybrid_search(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<Value>,
) -> Result<Json<Value>, ApiError> {
    let started = Instant::now();
    let k = requested_k(&body);
    let depth = (k * 4).max(40);
    let mut vector_req = json!({ "vector": body["vector"], "k": depth });
    let mut text_req = json!({ "query": body["query"], "k": depth });
    for field in ["filter", "with_payload"] {
        if let Some(v) = body.get(field) {
            vector_req[field] = v.clone();
            text_req[field] = v.clone();
        }
    }
    if let Some(ef) = body.get("ef") {
        vector_req["ef"] = ef.clone();
    }
    let (vector_path, text_path) =
        (format!("/v1/collections/{name}/search"), format!("/v1/collections/{name}/search/text"));
    let (by_vector, by_text) = tokio::join!(
        s.all(Method::POST, &vector_path, Some(&vector_req)),
        s.all(Method::POST, &text_path, Some(&text_req)),
    );
    let by_vector = merge_hits(&by_vector?, depth);
    let by_text = merge_hits(&by_text?, depth);
    let hits = fuse(&[&by_vector, &by_text], k);
    Ok(Json(json!({ "hits": hits, "took_ms": started.elapsed().as_secs_f64() * 1000.0 })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_spread_evenly_over_shards() {
        let mut counts = [0usize; 3];
        for id in 0..30_000 {
            counts[shard_of(id, 3)] += 1;
        }
        assert!(counts.iter().all(|c| (9_500..10_500).contains(c)), "{counts:?}");
        assert_eq!(shard_of(42, 3), shard_of(42, 3));
        assert_eq!(shard_of(42, 1), 0);
    }

    #[test]
    fn merge_keeps_the_best_k_across_shards() {
        let a = json!({ "hits": [{"id": 1, "score": 0.9}, {"id": 2, "score": 0.5}] });
        let b = json!({ "hits": [{"id": 3, "score": 0.95}, {"id": 4, "score": 0.1}] });
        let ids: Vec<u64> = merge_hits(&[a, b], 3).iter().map(|h| h["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [3, 1, 2]);
    }

    #[test]
    fn fusion_rewards_agreement_and_keeps_payloads() {
        let v = [json!({"id": 1, "score": 0.9, "payload": {"t": "a"}}), json!({"id": 2, "score": 0.8})];
        let t = [json!({"id": 2, "score": 7.0}), json!({"id": 3, "score": 5.0})];
        let fused = fuse(&[&v, &t], 10);
        assert_eq!(fused[0]["id"], 2);
        assert_eq!(fused.iter().find(|h| h["id"] == 1).unwrap()["payload"]["t"], "a");
        assert_eq!(fused.len(), 3);
    }

    #[tokio::test]
    async fn join_all_returns_results_in_order() {
        let futs = (0..5u64).map(|i| async move {
            tokio::time::sleep(Duration::from_millis(10 * (5 - i))).await;
            i
        });
        assert_eq!(futures_join_all(futs).await, [0, 1, 2, 3, 4]);
    }
}
