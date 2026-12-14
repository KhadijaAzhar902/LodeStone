//! REST API of a leader or follower node.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use lodestone_core::{
    CollectionConfig, Engine, Error, HybridSearchRequest, Point, SearchRequest, TextSearchRequest,
};

use crate::error::{ApiError, JsonBody};
use crate::metrics::{CollectionGauges, Metrics};

/// Largest number of points in one upsert request.
pub const MAX_BATCH: usize = 10_000;
/// Header carrying the leader's sequence number in replication responses.
pub const SEQ_HEADER: &str = "x-lodestone-seq";

pub struct AppState {
    pub engine: Arc<Engine>,
    pub metrics: Metrics,
    pub api_key: Option<String>,
    /// Set for a follower: the leader it copies.
    pub leader: Option<String>,
    /// False for a follower until its first complete replication round.
    pub ready: AtomicBool,
}

impl AppState {
    fn writable(&self) -> Result<(), ApiError> {
        match &self.leader {
            None => Ok(()),
            Some(leader) => Err(ApiError::new(
                StatusCode::CONFLICT,
                "read_only",
                format!("this node is a read-only follower; send writes to the leader at {leader}"),
            )),
        }
    }
}

type Shared = State<Arc<AppState>>;

/// Runs engine work on the blocking pool so it does not stall the async runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> lodestone_core::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::from)
}

pub fn router(state: Arc<AppState>, max_body_bytes: usize) -> Router {
    let v1 = Router::new()
        .route("/v1/collections", get(list_collections))
        .route("/v1/collections/{name}", put(create_collection).get(collection_info).delete(drop_collection))
        .route("/v1/collections/{name}/points", put(upsert))
        .route("/v1/collections/{name}/points/delete", post(delete_points))
        .route("/v1/collections/{name}/points/{id}", get(get_point))
        .route("/v1/collections/{name}/search", post(search))
        .route("/v1/collections/{name}/search/text", post(text_search))
        .route("/v1/collections/{name}/search/hybrid", post(hybrid_search))
        .route("/v1/collections/{name}/snapshot", post(snapshot))
        .route("/v1/collections/{name}/optimize", post(optimize))
        .route("/internal/catalog", get(catalog))
        .route("/internal/collections/{name}/wal", get(wal_frames))
        .route("/internal/collections/{name}/snapshot", get(snapshot_bytes))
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

/// Records request counts and latency per route template.
async fn track(State(s): Shared, req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>().map(|p| p.as_str().to_string());
    let started = Instant::now();
    let resp = next.run(req).await;
    if let Some(route) = route {
        s.metrics.observe(&route, resp.status().as_u16(), started.elapsed());
    }
    resp
}

/// Compares in constant time, so response timing does not reveal how much of a key matched.
pub fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")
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

async fn readyz(State(s): Shared) -> Response {
    let role = if s.leader.is_some() { "follower" } else { "leader" };
    if s.ready.load(Ordering::Acquire) {
        Json(json!({ "ready": true, "role": role })).into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "ready": false, "role": role }))).into_response()
    }
}

async fn metrics(State(s): Shared) -> Response {
    let gauges: Vec<CollectionGauges> = s
        .engine
        .list()
        .iter()
        .map(|c| {
            let i = c.info();
            CollectionGauges {
                name: c.name().to_string(),
                points: i.info.points,
                deleted: i.info.deleted,
                wal_bytes: i.wal_bytes,
                seq: i.seq,
                memory_bytes: i.info.memory_bytes,
            }
        })
        .collect();
    let body = s.metrics.render(&gauges, s.leader.is_some());
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], body).into_response()
}

async fn list_collections(State(s): Shared) -> Json<Value> {
    let list: Vec<Value> = s
        .engine
        .list()
        .iter()
        .map(|c| {
            let i = c.info();
            json!({ "name": c.name(), "points": i.info.points, "dim": i.info.config.dim, "metric": i.info.config.metric })
        })
        .collect();
    Json(json!({ "collections": list }))
}

async fn create_collection(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(config): JsonBody<CollectionConfig>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    s.writable()?;
    let engine = s.engine.clone();
    let n = name.clone();
    let c = blocking(move || engine.create(&n, config)).await?;
    Ok((StatusCode::CREATED, Json(json!({ "name": name, "config": c.config() }))))
}

async fn collection_info(State(s): Shared, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    let c = s.engine.get(&name)?;
    let mut v = serde_json::to_value(c.info()).map_err(|e| ApiError::internal(e.to_string()))?;
    v["name"] = json!(name);
    Ok(Json(v))
}

async fn drop_collection(State(s): Shared, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    s.writable()?;
    let engine = s.engine.clone();
    let n = name.clone();
    if blocking(move || engine.drop_collection(&n)).await? {
        Ok(Json(json!({ "dropped": name })))
    } else {
        Err(Error::NoSuchCollection(name).into())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpsertBody {
    points: Vec<Point>,
}

async fn upsert(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<UpsertBody>,
) -> Result<Json<Value>, ApiError> {
    s.writable()?;
    if body.points.len() > MAX_BATCH {
        return Err(ApiError::bad_request(format!(
            "{} points in one request; send at most {MAX_BATCH} per request",
            body.points.len()
        )));
    }
    let c = s.engine.get(&name)?;
    let ack = blocking(move || c.upsert(body.points)).await?;
    Ok(Json(json!({ "seq": ack.seq, "upserted": ack.affected })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteBody {
    ids: Vec<u64>,
}

async fn delete_points(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(body): JsonBody<DeleteBody>,
) -> Result<Json<Value>, ApiError> {
    s.writable()?;
    let c = s.engine.get(&name)?;
    let ack = blocking(move || c.delete(body.ids)).await?;
    Ok(Json(json!({ "seq": ack.seq, "deleted": ack.affected })))
}

async fn get_point(
    State(s): Shared,
    Path((name, id)): Path<(String, String)>,
) -> Result<Json<Point>, ApiError> {
    let id: u64 = id.parse().map_err(|_| ApiError::bad_request(format!("{id:?} is not a point id")))?;
    let c = s.engine.get(&name)?;
    c.get(id).map(Json).ok_or_else(|| ApiError::not_found(format!("point {id} does not exist")))
}

fn hits_response(hits: Vec<lodestone_core::Hit>, started: Instant) -> Json<Value> {
    Json(json!({ "hits": hits, "took_ms": started.elapsed().as_secs_f64() * 1000.0 }))
}

async fn search(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(req): JsonBody<SearchRequest>,
) -> Result<Json<Value>, ApiError> {
    let started = Instant::now();
    let c = s.engine.get(&name)?;
    Ok(hits_response(blocking(move || c.search(&req)).await?, started))
}

async fn text_search(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(req): JsonBody<TextSearchRequest>,
) -> Result<Json<Value>, ApiError> {
    let started = Instant::now();
    let c = s.engine.get(&name)?;
    Ok(hits_response(blocking(move || c.text_search(&req)).await?, started))
}

async fn hybrid_search(
    State(s): Shared,
    Path(name): Path<String>,
    JsonBody(req): JsonBody<HybridSearchRequest>,
) -> Result<Json<Value>, ApiError> {
    let started = Instant::now();
    let c = s.engine.get(&name)?;
    Ok(hits_response(blocking(move || c.hybrid_search(&req)).await?, started))
}

async fn snapshot(State(s): Shared, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    let c = s.engine.get(&name)?;
    let seq = blocking(move || c.snapshot()).await?;
    Ok(Json(json!({ "seq": seq })))
}

async fn optimize(State(s): Shared, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    s.writable()?;
    let c = s.engine.get(&name)?;
    let info = blocking(move || c.optimize()).await?;
    Ok(Json(json!(info)))
}

async fn catalog(State(s): Shared) -> Json<Value> {
    let list: Vec<Value> =
        s.engine.list().iter().map(|c| json!({ "name": c.name(), "config": c.config() })).collect();
    Json(json!({ "collections": list }))
}

#[derive(Deserialize)]
struct WalQuery {
    after: u64,
    #[serde(default = "default_max_bytes")]
    max_bytes: usize,
}

fn default_max_bytes() -> usize {
    8 << 20
}

fn binary(body: Vec<u8>, seq: u64) -> Response {
    let mut resp = Bytes::from(body).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(SEQ_HEADER, HeaderValue::from(seq));
    resp
}

async fn wal_frames(
    State(s): Shared,
    Path(name): Path<String>,
    Query(q): Query<WalQuery>,
) -> Result<Response, ApiError> {
    let c = s.engine.get(&name)?;
    let (frames, seq) = blocking(move || c.frames_after(q.after, q.max_bytes.clamp(1, 64 << 20))).await?;
    Ok(binary(frames, seq))
}

async fn snapshot_bytes(State(s): Shared, Path(name): Path<String>) -> Result<Response, ApiError> {
    let c = s.engine.get(&name)?;
    let c2 = c.clone();
    let bytes = blocking(move || c2.snapshot_bytes()).await?;
    Ok(binary(bytes, c.seq()))
}
