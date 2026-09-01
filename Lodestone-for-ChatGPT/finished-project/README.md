# Lodestone

A vector search engine written in Rust. It stores embeddings with JSON payloads, finds nearest
neighbours with an HNSW index, filters on payload fields, combines vector and keyword (BM25)
search, keeps every acknowledged write in a write-ahead log, and scales out with read replicas
and sharding.

```sh
docker compose up --build        # leader on :7700, read-only follower on :7701, Prometheus on :9090
```

## Features

| | |
|---|---|
| **Vector search** | HNSW graph (Malkov & Yashunin) with the neighbour-selection heuristic; cosine, dot product or Euclidean distance; `ef` per request; exact search for checking recall. |
| **Filters** | `must` / `should` / `must_not` on payload fields: match, any, numeric range, exists, ids, dotted paths, nesting. Very selective filters switch to an exact scan automatically. |
| **Hybrid search** | BM25 keyword index on a payload field, fused with vector results by reciprocal rank fusion. |
| **Durability** | Checksummed write-ahead log written before every acknowledgement; snapshots; recovery that cuts off a torn last record. Tested by killing the process during writes. |
| **Replication** | Followers copy the leader's log record for record and fall back to a full snapshot when they are too far behind. |
| **Sharding** | A stateless router spreads points by id hash and merges search results from all shards. |
| **Operations** | REST API, API key, Prometheus metrics, health and readiness checks, JSON logs, Docker image, Compose and CI. |
| **Clients** | Python client (sync and asyncio) and a question-answering example with Claude. |

## Quick start

```sh
cargo run --release -p lodestone-server          # or: docker compose up --build

curl -X PUT localhost:7700/v1/collections/docs \
  -d '{"dim": 3, "metric": "cosine", "text_field": "text"}' -H 'content-type: application/json'

curl -X PUT localhost:7700/v1/collections/docs/points -H 'content-type: application/json' -d '{"points": [
  {"id": 1, "vector": [0.9, 0.1, 0.0], "payload": {"text": "snapshots and the write-ahead log", "lang": "en"}},
  {"id": 2, "vector": [0.1, 0.9, 0.0], "payload": {"text": "replicas follow the leader", "lang": "en"}},
  {"id": 3, "vector": [0.0, 0.2, 0.9], "payload": {"text": "Schnappschüsse und Protokoll", "lang": "de"}}]}'

curl localhost:7700/v1/collections/docs/search -H 'content-type: application/json' \
  -d '{"vector": [1, 0, 0], "k": 2, "filter": {"must": [{"key": "lang", "match": "en"}]}, "with_payload": true}'

curl localhost:7700/v1/collections/docs/search/hybrid -H 'content-type: application/json' \
  -d '{"vector": [0, 1, 0], "query": "write-ahead log", "k": 2}'
```

From Python ([`clients/python`](clients/python)):

```python
from lodestone_client import Lodestone, Point
from lodestone_client import filters as f

db = Lodestone("http://localhost:7700")
db.upsert("docs", [Point(4, [0.5, 0.5, 0.0], {"text": "sharding by id", "lang": "en"})])
hits = db.search("docs", [1, 0, 0], k=3, filter=f.where(f.match("lang", "en")))
```

[`examples/rag`](examples/rag) answers questions about a folder of documents: Lodestone
retrieves with hybrid search, Claude answers with citations.

## Performance

SIFT1M (1,000,000 vectors × 128 dimensions, L2) on a 4-core laptop CPU (Intel i5-8250U), one
search thread:

| ef | recall@10 | queries/s | p50 | p99 |
|---:|---:|---:|---:|---:|
| 64 | 0.968 | 1,683 | 0.55 ms | 1.75 ms |
| 128 (default) | 0.991 | 1,036 | 0.92 ms | 2.90 ms |
| 256 | 0.998 | 505 | 1.91 ms | 4.71 ms |

Searches scale with threads: 4,682 queries/s at `ef = 128` with eight threads. Over HTTP, with the
client on the same laptop, a server holding 100,000 vectors answered 5,365 searches per second
from 32 concurrent clients.

Details, methodology and more numbers: [docs/benchmarks.md](docs/benchmarks.md).

## How it works

* **Engine** (`crates/lodestone-core`): vectors in one contiguous buffer, an HNSW graph over
  internal offsets, payloads, a BM25 index, and a tombstone set; updates append and mark the old
  version deleted, `optimize` rebuilds without them.
* **Durability**: write lock, append a CRC-framed record to the log (fsync by default), apply,
  acknowledge. Snapshots are written under the read lock while searches continue, then the log is
  trimmed to the records after the snapshot.
* **Replication**: followers pull raw log frames after their sequence number and append them to
  their own log unchanged; a leader that has compacted those records answers `410` and the
  follower installs a snapshot instead.
* **Sharding**: the router sends each point to `hash(id) mod N` and fans searches out to every
  shard, keeping the best `k`, which is exact for vector search.

More in [docs/architecture.md](docs/architecture.md). API reference: [docs/api.md](docs/api.md).
Configuration, backups and monitoring: [docs/operations.md](docs/operations.md).

## Layout

```text
crates/lodestone-core     engine: HNSW, filters, BM25, collection, write-ahead log, snapshots
crates/lodestone-server   the `lodestone` binary: REST API, replication, router, metrics
crates/lodestone-bench    recall/QPS benchmarks and an HTTP load generator
clients/python            Python client
examples/rag              question answering over documents with Claude
deploy/                   Prometheus configuration for Compose
docs/                     architecture, API, operations, benchmarks
```

## Development

```sh
cargo test --workspace            # unit tests, plus integration tests that start real servers:
                                  # API, crash recovery, replication and the sharding router
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo run --release -p lodestone-bench -- ann --n 100000 --dim 128
```

## Limits and non-goals

* The whole collection lives in memory (about 800 MiB per million 128-dimensional vectors, plus payloads).
* Inserts into one collection are single-threaded; searches run in parallel.
* Replication is asynchronous and there is no automatic failover or leader election.
* Shard count is fixed once data is written; there is no rebalancing.

## License

MIT
