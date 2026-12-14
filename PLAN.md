# Lodestone: commit plan

40 commits on 40 different dates from September to December: one commit
per date, scattered unevenly through each month (some runs of consecutive days, some quiet
stretches). Each commit is one patch file in `C:\Users\LENOVO\lodestone-patches\patches`, numbered in the order it
must be applied. Applying all of them in order rebuilds the finished project in
`C:\Users\LENOVO\lodestone` exactly, byte for byte.

Every patch was applied in order to an empty repository and checked (see `validation\REPORT.md`):
the tree matched the plan, and whatever the patch touched passed `cargo fmt --check`, clippy with
warnings as errors and the full test suite, or ruff, ruff format, mypy --strict and pytest for
the Python client. After the last patch the Python client's live test passed against a real
server and the RAG example ingested and searched the docs.

Nothing here commits or pushes for you.

## Summary by month

| Month | Commits | Focus |
|---|---|---|
| September | 13 | The engine: distance functions, HNSW, filters, BM25, snapshots, write-ahead log |
| October | 14 | The server: REST API, metrics, API key, crash test, replication, sharding, Docker, CI |
| November | 10 | Python client, HTTP load test, RAG example, documentation, memory and throughput |
| December | 3 | Benchmark results, README, release 0.1.0 |

## Schedule

| Date | Patch | Commit |
|---|---|---|
| 1 September | `0001` | Start the Lodestone workspace with the distance functions |
| 2 September | `0002` | Add the HNSW index |
| 3 September | `0003` | Add payload filters |
| 4 September | `0004` | Add collections: upsert, delete, get and filtered search |
| 6 September | `0005` | Scan very selective filters exactly instead of walking the graph |
| 8 September | `0006` | Add a BM25 keyword index |
| 12 September | `0007` | Add keyword and hybrid search to collections |
| 16 September | `0008` | Add checksummed binary encoding helpers |
| 17 September | `0009` | Write and read collection snapshots |
| 19 September | `0010` | Add the write-ahead log |
| 21 September | `0011` | Add the durable engine: collections on disk with log replay |
| 26 September | `0012` | Add optimize: rebuild the index without deleted entries |
| 29 September | `0013` | Add the ann benchmark |
| 2 October | `0014` | Add the HTTP server |
| 5 October | `0015` | Expose Prometheus metrics |
| 7 October | `0016` | Protect the API with an optional key |
| 8 October | `0017` | Add periodic fsync and automatic snapshots |
| 10 October | `0018` | Test that acknowledged writes survive hard kills |
| 14 October | `0019` | Fix filter errors being reported as invalid JSON |
| 15 October | `0020` | Let a follower read the log and snapshots of a collection |
| 18 October | `0021` | Add internal endpoints for replication |
| 19 October | `0022` | Add read-only followers that replicate a leader |
| 20 October | `0023` | Add a router that shards collections across nodes |
| 23 October | `0024` | Add a healthcheck command and --version |
| 24 October | `0025` | Add a Dockerfile |
| 28 October | `0026` | Add a Compose setup with replication, sharding and Prometheus |
| 31 October | `0027` | Add CI |
| 4 November | `0028` | Add a Python client |
| 6 November | `0029` | Add an asyncio client |
| 7 November | `0030` | Run the Python client's checks in CI against a real server |
| 8 November | `0031` | Add an HTTP load test to the benchmark tool |
| 9 November | `0032` | Add a retrieval-augmented generation example |
| 11 November | `0033` | Document the architecture |
| 12 November | `0034` | Document the REST API |
| 17 November | `0035` | Document operations |
| 23 November | `0036` | Report approximate memory per collection |
| 26 November | `0037` | Measure multi-threaded throughput over a fixed time |
| 1 December | `0038` | Add benchmark results |
| 11 December | `0039` | Write the README |
| 14 December | `0040` | Release 0.1.0 |

## One-time setup (PowerShell)

You need Git, Rust 1.85 or newer from [rustup](https://rustup.rs) (stable is fine), and
[uv](https://docs.astral.sh/uv/) for the Python client (it installs Python 3.13).

```powershell
New-Item -ItemType Directory -Force "C:\Users\LENOVO\lodestone-repo" | Out-Null
Set-Location "C:\Users\LENOVO\lodestone-repo"
git init -b main
git config core.autocrlf false      # the patches use LF line endings; keep them as they are
git remote add origin https://github.com/YOUR-NAME/lodestone.git
$P = "C:\Users\LENOVO\lodestone-patches\patches"
```

## Shortcut: apply-next.ps1

`apply-next.ps1` works out the next patch from the number of commits you already have, applies it,
runs the Rust tests and/or the Python client tests for what changed, and prints the commit
commands. It never commits or pushes.

```powershell
Set-Location "C:\Users\LENOVO\lodestone-repo"
powershell -ExecutionPolicy Bypass -File C:\Users\LENOVO\lodestone-patches\apply-next.ps1
```

## Every patch, with exact commands

`git apply --check` changes nothing; if it reports an error, stop: the previous patch was not
applied or committed. The test lines are optional checks; the patches already passed them.
The first `cargo test` downloads crates and compiles everything, which takes a few minutes.

### September

#### 0001 · 1 September · Start the Lodestone workspace with the distance functions

```powershell
git apply --check "$P\0001-start-the-lodestone-workspace-with-the-distance-functions.patch"
git apply --whitespace=nowarn "$P\0001-start-the-lodestone-workspace-with-the-distance-functions.patch"
cargo test --workspace
git add -A
git commit -m 'Start the Lodestone workspace with the distance functions' -m 'Cargo workspace with the lodestone-core crate. Cosine, dot product and L2 distance with
unrolled loops; scores are reported so that higher always means closer.'
git push -u origin main
```

#### 0002 · 2 September · Add the HNSW index

```powershell
git apply --check "$P\0002-add-the-hnsw-index.patch"
git apply --whitespace=nowarn "$P\0002-add-the-hnsw-index.patch"
cargo test --workspace
git add -A
git commit -m 'Add the HNSW index' -m 'Hierarchical navigable small world graph with the neighbour selection heuristic from the
paper, deterministic levels and reusable visited lists. Vectors are stored contiguously.
Tests are built with optimisations because they build indexes of thousands of points.'
git push
```

#### 0003 · 3 September · Add payload filters

```powershell
git apply --check "$P\0003-add-payload-filters.patch"
git apply --whitespace=nowarn "$P\0003-add-payload-filters.patch"
cargo test --workspace
git add -A
git commit -m 'Add payload filters' -m 'must / should / must_not clauses with match, any, range, exists and has_id conditions,
dotted paths into nested objects and nested filters. Invalid filters fail while parsing
with a message that names the problem.'
git push
```

#### 0004 · 4 September · Add collections: upsert, delete, get and filtered search

```powershell
git apply --check "$P\0004-add-collections-upsert-delete-get-and-filtered-search.patch"
git apply --whitespace=nowarn "$P\0004-add-collections-upsert-delete-get-and-filtered-search.patch"
cargo test --workspace
git add -A
git commit -m 'Add collections: upsert, delete, get and filtered search' -m 'A collection keeps vectors, ids, payloads and the graph together. Updates and deletes mark
the old entry as deleted; searches skip deleted entries and apply the filter while walking
the graph. exact: true compares against every point, for checking recall.'
git push
```

#### 0005 · 6 September · Scan very selective filters exactly instead of walking the graph

```powershell
git apply --check "$P\0005-scan-very-selective-filters-exactly-instead-of-walking-the-g.patch"
git apply --whitespace=nowarn "$P\0005-scan-very-selective-filters-exactly-instead-of-walking-the-g.patch"
cargo test --workspace
git add -A
git commit -m 'Scan very selective filters exactly instead of walking the graph' -m 'When only a few points match, the graph search visits many rejected nodes for every
accepted one and can miss matches. The share of matching points is estimated from a sample;
below 3% the matches are scanned exactly, above it the candidate list is widened in
proportion.'
git push
```

#### 0006 · 8 September · Add a BM25 keyword index

```powershell
git apply --check "$P\0006-add-a-bm25-keyword-index.patch"
git apply --whitespace=nowarn "$P\0006-add-a-bm25-keyword-index.patch"
cargo test --workspace
git add -A
git commit -m 'Add a BM25 keyword index' -m 'Tokenizer with lowercasing and a small stopword list, an inverted index with BM25 scoring
(k1 = 1.2, b = 0.75), and reciprocal rank fusion for combining ranked lists.'
git push
```

#### 0007 · 12 September · Add keyword and hybrid search to collections

```powershell
git apply --check "$P\0007-add-keyword-and-hybrid-search-to-collections.patch"
git apply --whitespace=nowarn "$P\0007-add-keyword-and-hybrid-search-to-collections.patch"
cargo test --workspace
git add -A
git commit -m 'Add keyword and hybrid search to collections' -m 'A collection can name a payload field as its text field; that field is indexed for keyword
search. Hybrid search runs the vector and keyword searches with the same filter and fuses
the two ranked lists with reciprocal rank fusion.'
git push
```

#### 0008 · 16 September · Add checksummed binary encoding helpers

```powershell
git apply --check "$P\0008-add-checksummed-binary-encoding-helpers.patch"
git apply --whitespace=nowarn "$P\0008-add-checksummed-binary-encoding-helpers.patch"
cargo test --workspace
git add -A
git commit -m 'Add checksummed binary encoding helpers' -m 'Little-endian readers and writers that keep a running CRC32, with length limits on
everything read so a corrupt file cannot ask for huge allocations.'
git push
```

#### 0009 · 17 September · Write and read collection snapshots

```powershell
git apply --check "$P\0009-write-and-read-collection-snapshots.patch"
git apply --whitespace=nowarn "$P\0009-write-and-read-collection-snapshots.patch"
cargo test --workspace
git add -A
git commit -m 'Write and read collection snapshots' -m 'A snapshot holds vectors, ids, the deleted set, payloads and the graph, so loading it does
not rebuild the index. It starts with a magic number and the sequence number it covers and
ends with a CRC32 of everything before it.'
git push
```

#### 0010 · 19 September · Add the write-ahead log

```powershell
git apply --check "$P\0010-add-the-write-ahead-log.patch"
git apply --whitespace=nowarn "$P\0010-add-the-write-ahead-log.patch"
cargo test --workspace
git add -A
git commit -m 'Add the write-ahead log' -m 'Every change is a frame: length, CRC32 and a body with the operation and its sequence
number. On open the log is read up to the first incomplete or corrupt frame and cut there,
which is what a crash in the middle of a write leaves behind.'
git push
```

#### 0011 · 21 September · Add the durable engine: collections on disk with log replay

```powershell
git apply --check "$P\0011-add-the-durable-engine-collections-on-disk-with-log-replay.patch"
git apply --whitespace=nowarn "$P\0011-add-the-durable-engine-collections-on-disk-with-log-replay.patch"
cargo test --workspace
git add -A
git commit -m 'Add the durable engine: collections on disk with log replay' -m 'Each collection lives in its own directory with config.json, snapshot.bin and wal.log.
A write is logged (and fsynced when configured) before it is applied, under the collection''s
write lock. On open the snapshot is loaded and the log replayed. Snapshots are written under
the read lock so searches continue, then the log is cut down to what the snapshot lacks.'
git push
```

#### 0012 · 26 September · Add optimize: rebuild the index without deleted entries

```powershell
git apply --check "$P\0012-add-optimize-rebuild-the-index-without-deleted-entries.patch"
git apply --whitespace=nowarn "$P\0012-add-optimize-rebuild-the-index-without-deleted-entries.patch"
cargo test --workspace
git add -A
git commit -m 'Add optimize: rebuild the index without deleted entries' -m 'Updates and deletes leave old entries in the graph. optimize builds a fresh index from the
live points while searches and writes go on, replays the writes made in the meantime from
the log, swaps the index in and writes a snapshot.'
git push
```

#### 0013 · 29 September · Add the ann benchmark

```powershell
git apply --check "$P\0013-add-the-ann-benchmark.patch"
git apply --whitespace=nowarn "$P\0013-add-the-ann-benchmark.patch"
cargo test --workspace
git add -A
git commit -m 'Add the ann benchmark' -m 'Builds an index in memory from synthetic clustered data or a TEXMEX dataset (SIFT, GIST)
and reports build speed, recall@k against exact results and queries per second for a range
of ef values.'
git push
```

### October

#### 0014 · 2 October · Add the HTTP server

```powershell
git apply --check "$P\0014-add-the-http-server.patch"
git apply --whitespace=nowarn "$P\0014-add-the-http-server.patch"
cargo test --workspace
git add -A
git commit -m 'Add the HTTP server' -m 'axum server exposing collections, points and vector, keyword and hybrid search under /v1,
configured with LODESTONE_* environment variables. Engine calls run on the blocking pool.
Errors have one JSON shape with a stable code. Integration tests start the real binary.'
git push
```

#### 0015 · 5 October · Expose Prometheus metrics

```powershell
git apply --check "$P\0015-expose-prometheus-metrics.patch"
git apply --whitespace=nowarn "$P\0015-expose-prometheus-metrics.patch"
cargo test --workspace
git add -A
git commit -m 'Expose Prometheus metrics' -m 'Request counts and a latency histogram per route template, and gauges per collection,
written in the text exposition format without a metrics library.'
git push
```

#### 0016 · 7 October · Protect the API with an optional key

```powershell
git apply --check "$P\0016-protect-the-api-with-an-optional-key.patch"
git apply --whitespace=nowarn "$P\0016-protect-the-api-with-an-optional-key.patch"
cargo test --workspace
git add -A
git commit -m 'Protect the API with an optional key' -m 'With LODESTONE_API_KEY set, every /v1 request needs Authorization: Bearer <key>. The key
is compared in constant time. /healthz and /metrics stay open for probes and scrapers.'
git push
```

#### 0017 · 8 October · Add periodic fsync and automatic snapshots

```powershell
git apply --check "$P\0017-add-periodic-fsync-and-automatic-snapshots.patch"
git apply --whitespace=nowarn "$P\0017-add-periodic-fsync-and-automatic-snapshots.patch"
cargo test --workspace
git add -A
git commit -m 'Add periodic fsync and automatic snapshots' -m 'LODESTONE_FSYNC=periodic acknowledges writes once they are in the operating system''s page
cache and fsyncs every LODESTONE_FSYNC_INTERVAL_MS: a crash of the process loses nothing, a
power cut loses at most that interval. A collection is snapshotted once its log passes
LODESTONE_SNAPSHOT_WAL_MB, which bounds restart time.'
git push
```

#### 0018 · 10 October · Test that acknowledged writes survive hard kills

```powershell
git apply --check "$P\0018-test-that-acknowledged-writes-survive-hard-kills.patch"
git apply --whitespace=nowarn "$P\0018-test-that-acknowledged-writes-survive-hard-kills.patch"
cargo test --workspace
git add -A
git commit -m 'Test that acknowledged writes survive hard kills' -m 'Eight writers insert points while the server is killed and restarted three times; every
write the server acknowledged must be there afterwards, with both fsync modes.'
git push
```

#### 0019 · 14 October · Fix filter errors being reported as invalid JSON

```powershell
git apply --check "$P\0019-fix-filter-errors-being-reported-as-invalid-json.patch"
git apply --whitespace=nowarn "$P\0019-fix-filter-errors-being-reported-as-invalid-json.patch"
cargo test --workspace
git add -A
git commit -m 'Fix filter errors being reported as invalid JSON' -m 'Filters are parsed while the request body is deserialised, so a bad filter was rejected by
the JSON extractor with 422 invalid_json and serde''s position suffix. Report it as 400
invalid_filter with the filter''s own message, like the other filter errors.'
git push
```

#### 0020 · 15 October · Let a follower read the log and snapshots of a collection

```powershell
git apply --check "$P\0020-let-a-follower-read-the-log-and-snapshots-of-a-collection.patch"
git apply --whitespace=nowarn "$P\0020-let-a-follower-read-the-log-and-snapshots-of-a-collection.patch"
cargo test --workspace
git add -A
git commit -m 'Let a follower read the log and snapshots of a collection' -m 'frames_after returns raw log frames after a sequence number, or Compacted when a snapshot
already replaced them. apply_frames writes the same frames to the follower''s own log and
applies them, skipping records it has and refusing gaps. install_snapshot starts over from
the leader''s snapshot.'
git push
```

#### 0021 · 18 October · Add internal endpoints for replication

```powershell
git apply --check "$P\0021-add-internal-endpoints-for-replication.patch"
git apply --whitespace=nowarn "$P\0021-add-internal-endpoints-for-replication.patch"
cargo test --workspace
git add -A
git commit -m 'Add internal endpoints for replication' -m '/internal/catalog lists collections with their settings; the wal and snapshot endpoints
return binary bodies with the leader''s sequence number in x-lodestone-seq. They sit behind
the API key like /v1.'
git push
```

#### 0022 · 19 October · Add read-only followers that replicate a leader

```powershell
git apply --check "$P\0022-add-read-only-followers-that-replicate-a-leader.patch"
git apply --whitespace=nowarn "$P\0022-add-read-only-followers-that-replicate-a-leader.patch"
cargo test --workspace
git add -A
git commit -m 'Add read-only followers that replicate a leader' -m 'LODESTONE_ROLE=follower with LODESTONE_LEADER_URL: the node mirrors the leader''s catalog and
pulls each collection''s log, falling back to a snapshot when the leader has compacted past
it or was reset. Followers refuse writes with 409 read_only, report lag and errors in
/metrics, and answer /readyz only after the first complete round.'
git push
```

#### 0023 · 20 October · Add a router that shards collections across nodes

```powershell
git apply --check "$P\0023-add-a-router-that-shards-collections-across-nodes.patch"
git apply --whitespace=nowarn "$P\0023-add-a-router-that-shards-collections-across-nodes.patch"
cargo test --workspace
git add -A
git commit -m 'Add a router that shards collections across nodes' -m 'LODESTONE_ROLE=router with LODESTONE_SHARDS: points go to a shard by a hash of their id,
searches fan out to all shards in parallel and the best k are merged. Hybrid search merges
the vector and keyword lists first and fuses them at the router. A shard that is down gives
502, or 503 from /readyz.'
git push
```

#### 0024 · 23 October · Add a healthcheck command and --version

```powershell
git apply --check "$P\0024-add-a-healthcheck-command-and-version.patch"
git apply --whitespace=nowarn "$P\0024-add-a-healthcheck-command-and-version.patch"
cargo test --workspace
git add -A
git commit -m 'Add a healthcheck command and --version' -m '`lodestone healthcheck` asks the local server''s /readyz over a plain TCP connection, so a
container image needs no curl for its health check.'
git push
```

#### 0025 · 24 October · Add a Dockerfile

```powershell
git apply --check "$P\0025-add-a-dockerfile.patch"
git apply --whitespace=nowarn "$P\0025-add-a-dockerfile.patch"
git add -A
git commit -m 'Add a Dockerfile' -m 'Two-stage build: a stripped release binary on debian slim, running as an unprivileged user
with /data as the data directory and the healthcheck command as HEALTHCHECK.'
git push
```

#### 0026 · 28 October · Add a Compose setup with replication, sharding and Prometheus

```powershell
git apply --check "$P\0026-add-a-compose-setup-with-replication-sharding-and-prometheus.patch"
git apply --whitespace=nowarn "$P\0026-add-a-compose-setup-with-replication-sharding-and-prometheus.patch"
git add -A
git commit -m 'Add a Compose setup with replication, sharding and Prometheus' -m 'A leader with a follower by default; the sharded profile adds two shards behind a router.
Prometheus scrapes every node.'
git push
```

#### 0027 · 31 October · Add CI

```powershell
git apply --check "$P\0027-add-ci.patch"
git apply --whitespace=nowarn "$P\0027-add-ci.patch"
git add -A
git commit -m 'Add CI' -m 'Formatting, clippy with warnings as errors and the test suite, plus a job that builds the
Docker image and waits for it to report healthy.'
git push
```

### November

#### 0028 · 4 November · Add a Python client

```powershell
git apply --check "$P\0028-add-a-python-client.patch"
git apply --whitespace=nowarn "$P\0028-add-a-python-client.patch"
cargo test --workspace
Push-Location clients\python; uv sync --extra dev; uv run pytest -q; Pop-Location
git add -A
git commit -m 'Add a Python client' -m 'Typed client on httpx: collections, batched upserts, search, keyword and hybrid search,
and helpers for building filters. Server errors raise LodestoneError with status and code.
Unit tests use a mock transport; the live test runs when LODESTONE_TEST_URL is set.'
git push
```

#### 0029 · 6 November · Add an asyncio client

```powershell
git apply --check "$P\0029-add-an-asyncio-client.patch"
git apply --whitespace=nowarn "$P\0029-add-an-asyncio-client.patch"
cargo test --workspace
Push-Location clients\python; uv sync --extra dev; uv run pytest -q; Pop-Location
git add -A
git commit -m 'Add an asyncio client' -m 'AsyncLodestone mirrors the synchronous client on httpx.AsyncClient, reusing its request
building and response parsing.'
git push
```

#### 0030 · 7 November · Run the Python client's checks in CI against a real server

```powershell
git apply --check "$P\0030-run-the-python-client-s-checks-in-ci-against-a-real-server.patch"
git apply --whitespace=nowarn "$P\0030-run-the-python-client-s-checks-in-ci-against-a-real-server.patch"
git add -A
git commit -m 'Run the Python client''s checks in CI against a real server' -m 'ruff, mypy, and the unit tests plus the live test against a freshly built server.'
git push
```

#### 0031 · 8 November · Add an HTTP load test to the benchmark tool

```powershell
git apply --check "$P\0031-add-an-http-load-test-to-the-benchmark-tool.patch"
git apply --whitespace=nowarn "$P\0031-add-an-http-load-test-to-the-benchmark-tool.patch"
cargo test --workspace
git add -A
git commit -m 'Add an HTTP load test to the benchmark tool' -m '`lodestone-bench http` loads points through the REST API in batches, then runs concurrent
search clients for a fixed time and reports requests per second and latency percentiles.'
git push
```

#### 0032 · 9 November · Add a retrieval-augmented generation example

```powershell
git apply --check "$P\0032-add-a-retrieval-augmented-generation-example.patch"
git apply --whitespace=nowarn "$P\0032-add-a-retrieval-augmented-generation-example.patch"
git add -A
git commit -m 'Add a retrieval-augmented generation example' -m 'Ingests Markdown files as chunks with embeddings from any OpenAI-compatible endpoint (or a
hashing embedder for trying it offline), retrieves with hybrid search and asks Claude to
answer from the retrieved chunks, with server-side fallbacks enabled.'
git push
```

#### 0033 · 11 November · Document the architecture

```powershell
git apply --check "$P\0033-document-the-architecture.patch"
git apply --whitespace=nowarn "$P\0033-document-the-architecture.patch"
git add -A
git commit -m 'Document the architecture' -m 'How a collection is laid out in memory, how search, filtering and keyword search work, the
write path and recovery, replication and sharding, and the current limits.'
git push
```

#### 0034 · 12 November · Document the REST API

```powershell
git apply --check "$P\0034-document-the-rest-api.patch"
git apply --whitespace=nowarn "$P\0034-document-the-rest-api.patch"
git add -A
git commit -m 'Document the REST API' -m 'Every endpoint with its request and response bodies, filters and error codes.'
git push
```

#### 0035 · 17 November · Document operations

```powershell
git apply --check "$P\0035-document-operations.patch"
git apply --whitespace=nowarn "$P\0035-document-operations.patch"
git add -A
git commit -m 'Document operations' -m 'Configuration, durability choices, index parameters, backups, replication and sharding
setups, and the metrics to watch.'
git push
```

#### 0036 · 23 November · Report approximate memory per collection

```powershell
git apply --check "$P\0036-report-approximate-memory-per-collection.patch"
git apply --whitespace=nowarn "$P\0036-report-approximate-memory-per-collection.patch"
cargo test --workspace
git add -A
git commit -m 'Report approximate memory per collection' -m 'Collection info, /metrics and the ann benchmark now show an estimate of the memory held by
vectors, graph links and ids, which is what grows with the number of points. Payload
contents and the keyword index are not counted.'
git push
```

#### 0037 · 26 November · Measure multi-threaded throughput over a fixed time

```powershell
git apply --check "$P\0037-measure-multi-threaded-throughput-over-a-fixed-time.patch"
git apply --whitespace=nowarn "$P\0037-measure-multi-threaded-throughput-over-a-fixed-time.patch"
cargo test --workspace
git add -A
git commit -m 'Measure multi-threaded throughput over a fixed time' -m 'Three passes over a small query set mostly measured starting threads: with 100 queries the
8-thread figure was barely above the single-thread one. Workers now cycle through the
queries from different offsets until --seconds have passed.'
git push
```

### December

#### 0038 · 1 December · Add benchmark results

```powershell
git apply --check "$P\0038-add-benchmark-results.patch"
git apply --whitespace=nowarn "$P\0038-add-benchmark-results.patch"
git add -A
git commit -m 'Add benchmark results' -m 'SIFT1M and synthetic data on a laptop CPU: recall, latency, throughput, build time and
memory, with the commands to reproduce them.'
git push
```

#### 0039 · 11 December · Write the README

```powershell
git apply --check "$P\0039-write-the-readme.patch"
git apply --whitespace=nowarn "$P\0039-write-the-readme.patch"
git add -A
git commit -m 'Write the README' -m 'What Lodestone is, a quick start with Docker and curl, the feature list, benchmark
summary, and links to the documentation.'
git push
```

#### 0040 · 14 December · Release 0.1.0

```powershell
git apply --check "$P\0040-release-0-1-0.patch"
git apply --whitespace=nowarn "$P\0040-release-0-1-0.patch"
cargo test --workspace
Push-Location clients\python; uv sync --extra dev; uv run pytest -q; Pop-Location
git add -A
git commit -m 'Release 0.1.0' -m 'First release of the server, the benchmark tool and the Python client, with a changelog.'
git push
```

## If something goes wrong

- `git apply --check` fails: run `git status`. Uncommitted changes mean the previous patch was not
  committed. A commit made by hand in between means the patches no longer line up.
- To undo a patch applied but not committed: `git checkout -- .` then `git clean -fd`.
- `cargo test` needs the internet the first time, to download crates.
