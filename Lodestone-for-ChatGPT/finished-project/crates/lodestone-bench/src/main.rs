//! `lodestone-bench ann`: build an index in memory and measure recall and queries per second.
//! `lodestone-bench http`: load-test a running server's search endpoint.

mod data;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lodestone_core::{Collection, CollectionConfig, HnswParams, Metric, Point, SearchRequest};

const USAGE: &str = "\
usage:
  lodestone-bench ann  [--n 100000] [--dim 128] [--queries 1000] [--texmex PREFIX]
                       [--metric l2|cosine|dot] [--m 16] [--ef-construction 200] [--k 10]
                       [--efs 16,32,64,128,256] [--threads N] [--seconds 3]
  lodestone-bench http --url http://127.0.0.1:7700 [--collection bench] [--dim 128] [--n 100000]
                       [--concurrency 32] [--seconds 20] [--k 10] [--api-key KEY] [--skip-load]";

fn args() -> (String, HashMap<String, String>) {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().unwrap_or_default();
    let mut opts = HashMap::new();
    while let Some(a) = it.next() {
        match a.strip_prefix("--") {
            Some("skip-load") => {
                opts.insert("skip-load".into(), "1".into());
            }
            Some(key) => {
                let v = it.next().unwrap_or_else(|| fail(&format!("--{key} needs a value")));
                opts.insert(key.to_string(), v);
            }
            None => fail(&format!("unexpected argument {a:?}")),
        }
    }
    (cmd, opts)
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}\n{USAGE}");
    std::process::exit(2)
}

fn opt<T: std::str::FromStr>(opts: &HashMap<String, String>, key: &str, default: T) -> T {
    opts.get(key)
        .map_or(default, |v| v.parse().unwrap_or_else(|_| fail(&format!("--{key} {v:?} is not valid"))))
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let (cmd, opts) = args();
    match cmd.as_str() {
        "ann" => ann(&opts),
        "http" => tokio::runtime::Runtime::new().expect("runtime").block_on(http(&opts)),
        _ => fail("choose a command: ann or http"),
    }
}

fn ann(opts: &HashMap<String, String>) {
    let n: usize = opt(opts, "n", 100_000);
    let k: usize = opt(opts, "k", 10);
    let threads: usize = opt(opts, "threads", std::thread::available_parallelism().map_or(4, |p| p.get()));
    let seconds: f64 = opt(opts, "seconds", 3.0);
    let metric = match opts.get("metric").map_or("l2", String::as_str) {
        "l2" => Metric::L2,
        "cosine" => Metric::Cosine,
        "dot" => Metric::Dot,
        other => fail(&format!("unknown metric {other}")),
    };
    let params = HnswParams { m: opt(opts, "m", 16), ef_construction: opt(opts, "ef-construction", 200) };
    let efs: Vec<usize> = opts
        .get("efs")
        .map_or("16,32,64,128,256", String::as_str)
        .split(',')
        .map(|s| s.trim().parse().unwrap_or_else(|_| fail("--efs takes numbers like 16,64,256")))
        .collect();

    let started = Instant::now();
    let ds = match opts.get("texmex") {
        Some(prefix) => data::texmex(prefix, n, opt(opts, "queries", 1000))
            .unwrap_or_else(|e| fail(&format!("{prefix}: {e}"))),
        None => data::synthetic(n, opt(opts, "queries", 1000), opt(opts, "dim", 128), 42),
    };
    let source =
        opts.get("texmex").map_or("synthetic Gaussian clusters".to_string(), |p| format!("TEXMEX {p}"));
    println!("dataset: {source}: {} vectors, {} dims, {} queries", ds.base.len(), ds.dim, ds.queries.len());
    println!("loaded in {:.1}s", started.elapsed().as_secs_f64());

    let config = CollectionConfig { dim: ds.dim, metric, hnsw: params, text_field: None };
    let mut coll = Collection::new(config);
    let started = Instant::now();
    for (chunk_no, chunk) in ds.base.chunks(10_000).enumerate() {
        let points: Vec<Point> = chunk
            .iter()
            .enumerate()
            .map(|(i, v)| Point { id: (chunk_no * 10_000 + i) as u64, vector: v.clone(), payload: None })
            .collect();
        coll.apply_upsert(&points);
    }
    let build = started.elapsed().as_secs_f64();
    println!(
        "index built in {build:.1}s ({:.0} inserts/s, one thread; m={}, ef_construction={})",
        ds.base.len() as f64 / build,
        params.m,
        params.ef_construction
    );
    let memory = coll.info().memory_bytes;
    println!(
        "index memory: {:.1} MiB ({:.0} bytes per vector, {} of them raw vector data)",
        memory as f64 / (1024.0 * 1024.0),
        memory as f64 / ds.base.len() as f64,
        ds.dim * 4
    );

    // Ground truth: shipped with the dataset, or computed by exact search on all threads.
    let truth: Vec<Vec<u64>> = match &ds.truth {
        Some(t) => t.iter().map(|ids| ids.iter().take(k).map(|i| u64::from(*i)).collect()).collect(),
        None => {
            let started = Instant::now();
            let t = parallel_map(&ds.queries, threads, |q| {
                let r = SearchRequest { vector: q.clone(), k, exact: true, ..Default::default() };
                coll.search(&r).expect("search").iter().map(|h| h.id).collect()
            });
            println!("exact ground truth computed in {:.1}s", started.elapsed().as_secs_f64());
            t
        }
    };

    println!();
    println!("| ef | recall@{k} | QPS (1 thread) | p50 ms | p99 ms | QPS ({threads} threads) |");
    println!("|---:|---:|---:|---:|---:|---:|");
    for ef in efs {
        let mut latencies = Vec::with_capacity(ds.queries.len());
        let mut found = 0usize;
        let started = Instant::now();
        for (q, t) in ds.queries.iter().zip(&truth) {
            let r = SearchRequest { vector: q.clone(), k, ef: Some(ef), ..Default::default() };
            let t0 = Instant::now();
            let hits = coll.search(&r).expect("search");
            latencies.push(t0.elapsed().as_secs_f64() * 1000.0);
            found += hits.iter().filter(|h| t.contains(&h.id)).count();
        }
        let single_qps = ds.queries.len() as f64 / started.elapsed().as_secs_f64();
        latencies.sort_by(f64::total_cmp);
        let multi_qps = throughput(&ds.queries, threads, Duration::from_secs_f64(seconds), |q| {
            let r = SearchRequest { vector: q.clone(), k, ef: Some(ef), ..Default::default() };
            coll.search(&r).expect("search").len();
        });
        let recall = found as f64 / (truth.iter().map(Vec::len).sum::<usize>()) as f64;
        println!(
            "| {ef} | {recall:.4} | {single_qps:.0} | {:.3} | {:.3} | {multi_qps:.0} |",
            percentile(&latencies, 0.5),
            percentile(&latencies, 0.99)
        );
    }
}

/// Queries per second with `threads` workers cycling through the queries until `duration` has passed.
/// Each worker starts at a different offset so they do not all walk the same part of the graph.
fn throughput<T: Sync>(queries: &[T], threads: usize, duration: Duration, f: impl Fn(&T) + Sync) -> f64 {
    let stop = AtomicBool::new(false);
    let done = AtomicU64::new(0);
    let started = Instant::now();
    std::thread::scope(|s| {
        for w in 0..threads.max(1) {
            let (stop, done, f) = (&stop, &done, &f);
            s.spawn(move || {
                let mut i = w * queries.len() / threads.max(1);
                let mut count = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    f(&queries[i % queries.len()]);
                    i += 1;
                    count += 1;
                }
                done.fetch_add(count, Ordering::Relaxed);
            });
        }
        std::thread::sleep(duration);
        stop.store(true, Ordering::Relaxed);
    });
    done.load(Ordering::Relaxed) as f64 / started.elapsed().as_secs_f64()
}

fn parallel_map<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let chunk = items.len().div_ceil(threads.max(1)).max(1);
    std::thread::scope(|s| {
        let handles: Vec<_> =
            items.chunks(chunk).map(|c| s.spawn(|| c.iter().map(&f).collect::<Vec<R>>())).collect();
        handles.into_iter().flat_map(|h| h.join().expect("worker")).collect()
    })
}

async fn http(opts: &HashMap<String, String>) {
    let url = opts.get("url").cloned().unwrap_or_else(|| "http://127.0.0.1:7700".into());
    let name = opts.get("collection").cloned().unwrap_or_else(|| "bench".into());
    let dim: usize = opt(opts, "dim", 128);
    let n: usize = opt(opts, "n", 100_000);
    let k: usize = opt(opts, "k", 10);
    let concurrency: usize = opt(opts, "concurrency", 32);
    let seconds: u64 = opt(opts, "seconds", 20);
    let key = opts.get("api-key").cloned();
    let client = reqwest::Client::builder().pool_max_idle_per_host(concurrency).build().expect("client");
    let auth = |req: reqwest::RequestBuilder| match &key {
        Some(k) => req.bearer_auth(k),
        None => req,
    };
    let ds = data::synthetic(if opts.contains_key("skip-load") { 0 } else { n }, 2000, dim, 7);

    if !opts.contains_key("skip-load") {
        let cfg = serde_json::json!({ "dim": dim, "metric": "l2" });
        let resp =
            auth(client.put(format!("{url}/v1/collections/{name}"))).json(&cfg).send().await.expect("create");
        println!("create collection: HTTP {}", resp.status());
        let started = Instant::now();
        for (b, chunk) in ds.base.chunks(1000).enumerate() {
            let points: Vec<serde_json::Value> = chunk
                .iter()
                .enumerate()
                .map(|(i, v)| serde_json::json!({ "id": b * 1000 + i, "vector": v }))
                .collect();
            let resp = auth(client.put(format!("{url}/v1/collections/{name}/points")))
                .json(&serde_json::json!({ "points": points }))
                .send()
                .await
                .expect("upsert");
            assert!(resp.status().is_success(), "upsert failed: HTTP {}", resp.status());
        }
        let secs = started.elapsed().as_secs_f64();
        println!("loaded {n} points in {secs:.1}s ({:.0} points/s, batches of 1000)", n as f64 / secs);
    }

    let queries = Arc::new(ds.queries);
    let stop = Arc::new(AtomicBool::new(false));
    let errors = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let workers: Vec<_> = (0..concurrency)
        .map(|w| {
            let (client, queries, stop, errors) =
                (client.clone(), queries.clone(), stop.clone(), errors.clone());
            let (url, name, key) = (url.clone(), name.clone(), key.clone());
            tokio::spawn(async move {
                let mut lat = Vec::new();
                let mut i = w;
                while !stop.load(Ordering::Relaxed) {
                    let body = serde_json::json!({ "vector": queries[i % queries.len()], "k": k });
                    let mut req = client.post(format!("{url}/v1/collections/{name}/search")).json(&body);
                    if let Some(k) = &key {
                        req = req.bearer_auth(k);
                    }
                    let t0 = Instant::now();
                    match req.send().await {
                        Ok(r) if r.status().is_success() => {
                            let _ = r.bytes().await;
                            lat.push(t0.elapsed().as_secs_f64() * 1000.0);
                        }
                        _ => {
                            errors.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    i += concurrency;
                }
                lat
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    stop.store(true, Ordering::Relaxed);
    let mut lat = Vec::new();
    for w in workers {
        lat.extend(w.await.expect("worker"));
    }
    let secs = started.elapsed().as_secs_f64();
    lat.sort_by(f64::total_cmp);
    println!(
        "search: {concurrency} clients, {secs:.0}s: {:.0} req/s, p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, {} errors",
        lat.len() as f64 / secs,
        percentile(&lat, 0.5),
        percentile(&lat, 0.95),
        percentile(&lat, 0.99),
        errors.load(Ordering::Relaxed)
    );
}
