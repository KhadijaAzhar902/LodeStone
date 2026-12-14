//! Prometheus metrics in the text exposition format, without a metrics library.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const BUCKETS: [f64; 13] = [0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 10.0];

#[derive(Default)]
struct Histogram {
    counts: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
}

#[derive(Default)]
pub struct Metrics {
    requests: Mutex<BTreeMap<(String, u16), u64>>,
    latency: Mutex<BTreeMap<String, Histogram>>,
    lag: Mutex<BTreeMap<String, u64>>,
    replication_errors: AtomicU64,
}

/// Name, help text and value of a per-collection gauge.
type Gauge = (&'static str, &'static str, fn(&CollectionGauges) -> u64);

/// What the server reports per collection.
pub struct CollectionGauges {
    pub name: String,
    pub points: usize,
    pub deleted: usize,
    pub wal_bytes: u64,
    pub seq: u64,
    pub memory_bytes: usize,
}

impl Metrics {
    pub fn observe(&self, route: &str, status: u16, elapsed: Duration) {
        *self
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((route.to_string(), status))
            .or_default() += 1;
        let secs = elapsed.as_secs_f64();
        let mut latency = self.latency.lock().unwrap_or_else(|e| e.into_inner());
        let h = latency.entry(route.to_string()).or_default();
        if let Some(i) = BUCKETS.iter().position(|b| secs <= *b) {
            h.counts[i] += 1;
        }
        h.count += 1;
        h.sum += secs;
    }

    pub fn set_lag(&self, collection: &str, records: u64) {
        self.lag.lock().unwrap_or_else(|e| e.into_inner()).insert(collection.to_string(), records);
    }

    pub fn replication_error(&self) {
        self.replication_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub fn render(&self, collections: &[CollectionGauges], follower: bool) -> String {
        let mut out = String::new();
        out.push_str("# HELP lodestone_http_requests_total HTTP requests by route and status.\n");
        out.push_str("# TYPE lodestone_http_requests_total counter\n");
        for ((route, status), n) in self.requests.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let _ =
                writeln!(out, "lodestone_http_requests_total{{route=\"{route}\",status=\"{status}\"}} {n}");
        }
        out.push_str("# HELP lodestone_http_request_duration_seconds Time to answer a request.\n");
        out.push_str("# TYPE lodestone_http_request_duration_seconds histogram\n");
        for (route, h) in self.latency.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let mut cumulative = 0;
            for (b, c) in BUCKETS.iter().zip(h.counts) {
                cumulative += c;
                let _ = writeln!(
                    out,
                    "lodestone_http_request_duration_seconds_bucket{{route=\"{route}\",le=\"{b}\"}} {cumulative}"
                );
            }
            let _ = writeln!(
                out,
                "lodestone_http_request_duration_seconds_bucket{{route=\"{route}\",le=\"+Inf\"}} {}",
                h.count
            );
            let _ =
                writeln!(out, "lodestone_http_request_duration_seconds_sum{{route=\"{route}\"}} {}", h.sum);
            let _ = writeln!(
                out,
                "lodestone_http_request_duration_seconds_count{{route=\"{route}\"}} {}",
                h.count
            );
        }
        let gauges: [Gauge; 5] = [
            ("lodestone_collection_points", "Live points.", |c| c.points as u64),
            ("lodestone_collection_deleted_points", "Old point versions awaiting optimize.", |c| {
                c.deleted as u64
            }),
            ("lodestone_collection_wal_bytes", "Size of the write-ahead log.", |c| c.wal_bytes),
            ("lodestone_collection_seq", "Last applied sequence number.", |c| c.seq),
            ("lodestone_collection_memory_bytes", "Approximate memory of vectors, graph and ids.", |c| {
                c.memory_bytes as u64
            }),
        ];
        for (name, help, value) in gauges {
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} gauge");
            for c in collections {
                let _ = writeln!(out, "{name}{{collection=\"{}\"}} {}", c.name, value(c));
            }
        }
        if follower {
            out.push_str("# HELP lodestone_replication_lag_records Records the leader has that this follower has not applied.\n");
            out.push_str("# TYPE lodestone_replication_lag_records gauge\n");
            for (c, lag) in self.lag.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                let _ = writeln!(out, "lodestone_replication_lag_records{{collection=\"{c}\"}} {lag}");
            }
            out.push_str("# HELP lodestone_replication_errors_total Failed replication rounds.\n");
            out.push_str("# TYPE lodestone_replication_errors_total counter\n");
            let _ = writeln!(
                out,
                "lodestone_replication_errors_total {}",
                self.replication_errors.load(Ordering::Relaxed)
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_counters_histograms_and_gauges() {
        let m = Metrics::default();
        m.observe("/v1/collections/{name}/search", 200, Duration::from_millis(3));
        m.observe("/v1/collections/{name}/search", 200, Duration::from_secs(30));
        m.observe("/v1/collections/{name}/search", 400, Duration::from_micros(10));
        m.set_lag("docs", 4);
        let gauges = [CollectionGauges {
            name: "docs".into(),
            points: 10,
            deleted: 1,
            wal_bytes: 99,
            seq: 7,
            memory_bytes: 4096,
        }];
        let text = m.render(&gauges, true);
        assert!(text.contains(
            "lodestone_http_requests_total{route=\"/v1/collections/{name}/search\",status=\"200\"} 2"
        ));
        assert!(text.contains("le=\"0.005\"} 2"), "{text}"); // 10µs and 3ms
        assert!(text.contains("le=\"+Inf\"} 3"));
        assert!(text.contains("lodestone_collection_points{collection=\"docs\"} 10"));
        assert!(text.contains("lodestone_collection_memory_bytes{collection=\"docs\"} 4096"));
        assert!(text.contains("lodestone_replication_lag_records{collection=\"docs\"} 4"));
        assert!(!m.render(&gauges, false).contains("replication"));
    }
}
