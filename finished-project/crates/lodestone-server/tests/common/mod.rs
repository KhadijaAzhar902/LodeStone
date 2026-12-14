//! Starts real `lodestone` processes for the integration tests.

#![allow(dead_code)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub struct Node {
    pub url: String,
    pub data: PathBuf,
    env: Vec<(String, String)>,
    child: Option<Child>,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

impl Node {
    /// Starts a node with its own data directory under `dir` and waits until it answers.
    pub async fn start(dir: &Path, name: &str, env: &[(&str, &str)]) -> Node {
        let port = free_port();
        let data = dir.join(name);
        let mut env: Vec<(String, String)> =
            env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        env.push(("LODESTONE_LISTEN".into(), format!("127.0.0.1:{port}")));
        env.push(("LODESTONE_DATA_DIR".into(), data.display().to_string()));
        let mut node = Node { url: format!("http://127.0.0.1:{port}"), data, env, child: None };
        node.spawn().await;
        node
    }

    async fn spawn(&mut self) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lodestone"));
        cmd.env_clear()
            .envs(std::env::vars().filter(|(k, _)| !k.starts_with("LODESTONE_")))
            .envs(self.env.iter().cloned())
            .env("LODESTONE_LOG", "warn")
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        self.child = Some(cmd.spawn().expect("start lodestone"));
        let deadline = Instant::now() + Duration::from_secs(30);
        let client = reqwest::Client::new();
        loop {
            if client.get(format!("{}/healthz", self.url)).send().await.is_ok_and(|r| r.status().is_success())
            {
                return;
            }
            if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                panic!("lodestone exited during start: {status}");
            }
            assert!(Instant::now() < deadline, "lodestone did not start");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Terminates the process at once, like a crash or power cut of the process.
    pub fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub async fn restart(&mut self) {
        self.kill();
        self.spawn().await;
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.kill();
    }
}

#[derive(Clone)]
pub struct Api {
    pub client: reqwest::Client,
    pub base: String,
    pub key: Option<String>,
}

impl Api {
    pub fn new(base: &str) -> Api {
        Api { client: reqwest::Client::new(), base: base.into(), key: None }
    }

    pub fn with_key(base: &str, key: &str) -> Api {
        Api { key: Some(key.into()), ..Api::new(base) }
    }

    pub async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = self.client.request(method, format!("{}{path}", self.base));
        if let Some(k) = &self.key {
            req = req.bearer_auth(k);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.expect("request");
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    pub async fn get(&self, path: &str) -> (u16, Value) {
        self.call(reqwest::Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }

    pub async fn put(&self, path: &str, body: Value) -> (u16, Value) {
        self.call(reqwest::Method::PUT, path, Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> (u16, Value) {
        self.call(reqwest::Method::DELETE, path, None).await
    }

    pub async fn ok(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.call(method, path, body).await;
        assert!((200..300).contains(&status), "{path}: {status} {v}");
        v
    }
}

/// A deterministic point: vector on a circle in the first two dimensions, and a payload.
pub fn point(id: u64, dim: usize) -> Value {
    let angle = id as f32 * 0.37;
    let mut v = vec![0.0f32; dim];
    v[0] = angle.cos();
    v[1] = angle.sin();
    for (i, x) in v.iter_mut().enumerate().skip(2) {
        *x = ((id as f32 + i as f32) * 0.11).sin() * 0.1;
    }
    json!({ "id": id, "vector": v, "payload": { "group": id % 4, "text": format!("document number {id} in group {}", id % 4) } })
}

pub fn ids(hits: &Value) -> Vec<u64> {
    hits["hits"].as_array().unwrap().iter().map(|h| h["id"].as_u64().unwrap()).collect()
}

/// Polls until `check` passes or the timeout expires.
pub async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs(20);
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
