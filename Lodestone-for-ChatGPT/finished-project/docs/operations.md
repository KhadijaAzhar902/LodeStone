# Operations

## Configuration

Everything is set with environment variables.

| Variable | Default | |
|---|---|---|
| `LODESTONE_LISTEN` | `0.0.0.0:7700` | address to listen on |
| `LODESTONE_DATA_DIR` | `./data` | where collections are stored |
| `LODESTONE_ROLE` | `leader` | `leader`, `follower` or `router` |
| `LODESTONE_LEADER_URL` | | follower: the leader's base URL |
| `LODESTONE_SHARDS` | | router: comma-separated shard base URLs |
| `LODESTONE_FSYNC` | `always` | `always`: fsync before acknowledging each write; `periodic`: every `LODESTONE_FSYNC_INTERVAL_MS` |
| `LODESTONE_FSYNC_INTERVAL_MS` | `200` | |
| `LODESTONE_SNAPSHOT_WAL_MB` | `64` | snapshot a collection when its log grows past this |
| `LODESTONE_REPLICATION_INTERVAL_MS` | `250` | follower poll interval |
| `LODESTONE_API_KEY` | | require `Authorization: Bearer <key>`; followers and routers send it to their upstreams |
| `LODESTONE_MAX_BODY_MB` | `64` | largest request body |
| `LODESTONE_LOG` | `info` | log filter, e.g. `debug` or `lodestone_core=debug,info` |
| `LODESTONE_LOG_FORMAT` | `text` | `json` for log collectors |

`lodestone --version` prints the version; `lodestone healthcheck` exits 0 if the local server's
`/readyz` answers 200 (the Docker image uses it).

## Running it

```sh
cargo run --release -p lodestone-server                 # leader on :7700, data in ./data
docker compose up --build                               # leader :7700, follower :7701, Prometheus :9090
docker compose --profile sharded up --build             # adds two shards behind a router on :7710
```

## Durability choices

* `LODESTONE_FSYNC=always` (default): an acknowledged write survives a power cut. Each write
  request costs one fsync, so send points in batches (hundreds to thousands per request).
* `LODESTONE_FSYNC=periodic`: an acknowledged write has reached the operating system, so it
  survives a crash of the process (the crash test checks both modes), but a power cut can lose the
  last interval of writes. Much higher throughput for many small writes.

## Memory sizing

Everything is held in RAM: about `4 × dim` bytes per vector, roughly 200 bytes of graph links
and bookkeeping per point with `m = 16`, plus payloads. `optimize` temporarily needs a second copy.
See [benchmarks](benchmarks.md) for measured numbers.

## Tuning search

* `ef` per request is the main knob: higher finds more true neighbours and costs latency. Measure
  with `"exact": true` on a sample of real queries and pick the lowest `ef` that gives the recall
  you need. `lodestone-bench ann` prints the trade-off for a dataset.
* `m` (default 16) and `ef_construction` (default 200) are fixed per collection. Higher values
  give a better graph for high-dimensional or hard data at the cost of memory and insert speed.
* Many updates and deletes leave dead entries (`deleted` in the collection info); they slow
  searches a little and use memory. `POST /v1/collections/{name}/optimize` rebuilds without them.

## Backups

`POST /v1/collections/{name}/snapshot`, then copy the collection's directory
(`config.json`, `snapshot.bin`, `wal.log`). A log copied while writes continue may end in a
partial record; recovery cuts it off, so the copy restores to a consistent point. To restore,
stop the node, put the directory under `<data dir>/collections/`, start it.

## Followers and failover

Followers poll the leader and serve reads; `lodestone_replication_lag_records` shows how many
records each collection is behind. There is no automatic failover. To promote a follower:
stop writes to the old leader, wait until the lag is 0, restart the follower with
`LODESTONE_ROLE=leader`, and point clients (and other followers) at it.

## Monitoring

`/metrics` exposes:

| Metric | |
|---|---|
| `lodestone_http_requests_total{route,status}` | requests by route template and status |
| `lodestone_http_request_duration_seconds{route}` | latency histogram |
| `lodestone_collection_points{collection}` | live points |
| `lodestone_collection_deleted_points{collection}` | dead entries awaiting optimize |
| `lodestone_collection_wal_bytes{collection}` | log size since the last snapshot |
| `lodestone_collection_seq{collection}` | last applied sequence number |
| `lodestone_collection_memory_bytes{collection}` | estimated vectors + graph memory, without payloads |
| `lodestone_replication_lag_records{collection}` | follower only |
| `lodestone_replication_errors_total` | follower only |

Alerts worth having: replication lag growing, `wal_bytes` far above the snapshot threshold
(snapshots failing), a high rate of 5xx, and p99 search latency.
