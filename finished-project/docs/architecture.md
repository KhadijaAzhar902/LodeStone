# Architecture

Lodestone is a single Rust binary that plays one of three roles: **leader** (reads and writes),
**follower** (a read-only copy of a leader) or **router** (a stateless front for several shards).
The engine lives in the `lodestone-core` crate and knows nothing about HTTP; `lodestone-server`
wraps it in a REST API.

```mermaid
flowchart LR
    C[Clients] --> R[Router]
    R --> S1[Shard 1 leader]
    R --> S2[Shard 2 leader]
    S1 -. log .-> F1[Follower]
    S2 -. log .-> F2[Follower]
```

Each piece is optional: one leader on its own is a complete deployment.

## A collection in memory

| Part | Holds |
|---|---|
| `Vectors` | every vector, contiguous, addressed by an internal offset |
| `ids`, `offsets` | offset → point id and id → offset |
| `payloads` | the JSON payload of each offset |
| `deleted` | a bit set of offsets whose point was deleted or replaced |
| `Hnsw` | the graph index over offsets |
| `TextIndex` | BM25 postings for the configured text field |

Offsets only grow. Updating a point appends a new offset and marks the old one deleted, so the
graph never has to remove a node (which HNSW handles badly). `optimize` rebuilds the collection
from its live points when the share of dead offsets matters.

Cosine vectors are normalised once when stored, so a cosine comparison is one dot product.
Internally every metric becomes a distance where lower is closer; results report a score where
higher is always better (cosine similarity, dot product, negative Euclidean distance), which is
what lets the router merge results without knowing the metric.

## The index

HNSW (Malkov & Yashunin) with the paper's neighbour-selection heuristic. Each node has up to `2m`
links on layer 0 and `m` on the layers above; a node's top layer is drawn from a geometric
distribution with a deterministic generator, so rebuilding the same data gives the same graph.
Searches descend greedily through the upper layers, then run a best-first search with a candidate
list of `ef` entries on layer 0. Visited-node marks use an epoch counter, so a search does not
clear an array the size of the collection.

### Filtered search

A filter is a predicate on the id and payload (`must`, `should`, `must_not`, nested). Before a
filtered search the collection estimates the filter's selectivity from an evenly spaced sample of
up to 512 points:

* **matches below 3%**: scan all points, test the filter, and compute distances only for the
  matches. Exact, and faster than walking a graph where almost every node is rejected.
* **otherwise**: search the graph with the filter as an acceptance test. Rejected nodes are still
  traversed (so they do not cut the graph apart) but never returned, and `ef` is widened by the
  inverse of the selectivity so enough accepted nodes are collected.

### Keyword and hybrid search

The text index tokenises the configured payload field (lowercase, alphanumeric runs, a short
English stopword list) and keeps postings per term. Scores are BM25 (k1 = 1.2, b = 0.75), with
document frequencies counted over live points only. Hybrid search runs the vector and keyword
searches to a depth of `max(4k, 40)` each and fuses the two rankings with reciprocal rank fusion
(`1 / (60 + rank)`), which needs no score normalisation.

## Durability

```text
data/collections/<name>/config.json    settings
                        snapshot.bin   full state up to sequence number S
                        wal.log        every change after S
```

* **Write path.** A write takes the collection's write lock, validates the whole batch, gives it
  the next sequence number, appends one framed record (length, CRC32, body) to the log, fsyncs if
  `LODESTONE_FSYNC=always`, applies it in memory and releases the lock. A write is acknowledged
  only after its record is in the log.
* **Recovery.** Load `snapshot.bin` (checksummed), then replay log records with a sequence number
  above the snapshot's. A crash in the middle of an append leaves a short or corrupt last frame;
  the log is cut back to the last complete record.
* **Snapshots.** Written under the read lock, so searches continue: the collection is serialised
  to `snapshot.tmp`, fsynced and renamed over `snapshot.bin`. Then, under the write lock, the log
  is rewritten to keep only records newer than the snapshot. A crash at any point leaves either
  the old snapshot with the full log or the new snapshot with a log whose old records are skipped
  on replay. The server snapshots a collection automatically when its log passes
  `LODESTONE_SNAPSHOT_WAL_MB`.
* **Optimize.** Copies the live points under the read lock, builds a fresh collection without
  any lock, then takes the write lock, replays the log records written meanwhile onto the new
  collection, swaps it in and snapshots.

The crash test in `crates/lodestone-server/tests/crash.rs` kills the process during concurrent
writes, restarts it, and checks every acknowledged write, three times in a row, for both fsync
modes.

## Replication

A follower polls its leader (every 250 ms by default):

1. `GET /internal/catalog`: create collections it lacks, drop the ones the leader dropped or
   recreated with different settings.
2. For each collection, `GET /internal/collections/<name>/wal?after=<its sequence>`: the leader
   returns the raw log frames after that sequence number. The follower checks each frame and
   appends it to its own log unchanged before applying it, so both logs are identical.
3. If the leader answers `410 Gone` (a snapshot already replaced those records), or reports a
   sequence number below the follower's (the collection was recreated), the follower downloads
   `/internal/collections/<name>/snapshot` and installs it.

Replication is asynchronous and there is no automatic failover: a follower serves reads that can
be slightly stale, and promoting one is an operator action (restart it with
`LODESTONE_ROLE=leader`). Election (Raft or similar) is a deliberate non-goal for now.

## Sharding

The router hashes each point id (splitmix64) to one of N shards. Writes and point lookups go to
that shard; searches go to all shards in parallel, each returns its best `k`, and the router keeps
the best `k` overall. That is exact for vector search: the global top `k` is always inside the
union of the shards' top `k`. Keyword scores use per-shard BM25 statistics, a close approximation
when points are spread by hash. Hybrid search is fused at the router from the merged vector and
keyword rankings. The shard count is fixed when data is first written; resharding means
re-ingesting.

## Concurrency

Each collection has one `RwLock`: any number of searches run in parallel, a write excludes
them for as long as it takes to log and insert its batch. The HTTP server runs engine calls on
Tokio's blocking pool so CPU-heavy searches never stall the async runtime. Inserts into one
collection are single-threaded; different collections write in parallel.

## Limits

* Everything is in memory: `4 × dim` bytes per vector plus roughly 300 bytes of graph links, ids
  and spare array capacity per point, plus payloads. One million 128-dimensional points take
  about 800 MiB (measured on SIFT1M).
* At most 4096 dimensions, 10,000 points per upsert request, 1 MiB per payload, `k` ≤ 1000.
* `optimize` briefly needs memory for two copies of the collection.
