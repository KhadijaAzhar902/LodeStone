# Validation report

Every patch was applied in order with `git apply` to an empty repository. After each one the
tree was compared with the generated one and the checks below ran for whatever the patch
changed (`-` means not applicable yet, or nothing the check covers changed). Rust:
`cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
`cargo test --workspace --locked` (unit tests plus integration tests that start real servers,
kill them mid-write, replicate and shard). Python client (3.13): ruff, ruff format, mypy
--strict and pytest. The number after `ok` is the count of passing tests.

| # | Date | Commit | tree | fmt | clippy | cargo test | ruff | ruff format | mypy | pytest |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 1 September | Start the Lodestone workspace with the distance functions | ok | ok | ok | ok (4) | - | - | - | - |
| 2 | 2 September | Add the HNSW index | ok | ok | ok | ok (9) | - | - | - | - |
| 3 | 3 September | Add payload filters | ok | ok | ok | ok (15) | - | - | - | - |
| 4 | 4 September | Add collections: upsert, delete, get and filtered search | ok | ok | ok | ok (21) | - | - | - | - |
| 5 | 6 September | Scan very selective filters exactly instead of walking the graph | ok | ok | ok | ok (21) | - | - | - | - |
| 6 | 8 September | Add a BM25 keyword index | ok | ok | ok | ok (26) | - | - | - | - |
| 7 | 12 September | Add keyword and hybrid search to collections | ok | ok | ok | ok (27) | - | - | - | - |
| 8 | 16 September | Add checksummed binary encoding helpers | ok | ok | ok | ok (30) | - | - | - | - |
| 9 | 17 September | Write and read collection snapshots | ok | ok | ok | ok (32) | - | - | - | - |
| 10 | 19 September | Add the write-ahead log | ok | ok | ok | ok (36) | - | - | - | - |
| 11 | 21 September | Add the durable engine: collections on disk with log replay | ok | ok | ok | ok (40) | - | - | - | - |
| 12 | 26 September | Add optimize: rebuild the index without deleted entries | ok | ok | ok | ok (42) | - | - | - | - |
| 13 | 29 September | Add the ann benchmark | ok | ok | ok | ok (42) | - | - | - | - |
| 14 | 2 October | Add the HTTP server | ok | ok | ok | ok (46) | - | - | - | - |
| 15 | 5 October | Expose Prometheus metrics | ok | ok | ok | ok (47) | - | - | - | - |
| 16 | 7 October | Protect the API with an optional key | ok | ok | ok | ok (48) | - | - | - | - |
| 17 | 8 October | Add periodic fsync and automatic snapshots | ok | ok | ok | ok (48) | - | - | - | - |
| 18 | 10 October | Test that acknowledged writes survive hard kills | ok | ok | ok | ok (50) | - | - | - | - |
| 19 | 14 October | Fix filter errors being reported as invalid JSON | ok | ok | ok | ok (50) | - | - | - | - |
| 20 | 15 October | Let a follower read the log and snapshots of a collection | ok | ok | ok | ok (51) | - | - | - | - |
| 21 | 18 October | Add internal endpoints for replication | ok | ok | ok | ok (51) | - | - | - | - |
| 22 | 19 October | Add read-only followers that replicate a leader | ok | ok | ok | ok (53) | - | - | - | - |
| 23 | 20 October | Add a router that shards collections across nodes | ok | ok | ok | ok (58) | - | - | - | - |
| 24 | 23 October | Add a healthcheck command and --version | ok | ok | ok | ok (58) | - | - | - | - |
| 25 | 24 October | Add a Dockerfile | ok | - | - | - | - | - | - | - |
| 26 | 28 October | Add a Compose setup with replication, sharding and Prometheus | ok | - | - | - | - | - | - | - |
| 27 | 31 October | Add CI | ok | - | - | - | - | - | - | - |
| 28 | 4 November | Add a Python client | ok | ok | ok | ok (58) | ok | ok | ok | ok (7) |
| 29 | 6 November | Add an asyncio client | ok | ok | ok | ok (58) | ok | ok | ok | ok (8) |
| 30 | 7 November | Run the Python client's checks in CI against a real server | ok | - | - | - | - | - | - | - |
| 31 | 8 November | Add an HTTP load test to the benchmark tool | ok | ok | ok | ok (58) | - | - | - | - |
| 32 | 9 November | Add a retrieval-augmented generation example | ok | - | - | - | - | - | - | - |
| 33 | 11 November | Document the architecture | ok | - | - | - | - | - | - | - |
| 34 | 12 November | Document the REST API | ok | - | - | - | - | - | - | - |
| 35 | 17 November | Document operations | ok | - | - | - | - | - | - | - |
| 36 | 23 November | Report approximate memory per collection | ok | ok | ok | ok (58) | - | - | - | - |
| 37 | 26 November | Measure multi-threaded throughput over a fixed time | ok | ok | ok | ok (58) | - | - | - | - |
| 38 | 1 December | Add benchmark results | ok | - | - | - | - | - | - | - |
| 39 | 11 December | Write the README | ok | - | - | - | - | - | - | - |
| 40 | 14 December | Release 0.1.0 | ok | ok | ok | ok (58) | ok | ok | ok | ok (8) |

After the last patch:

- rag install: ok
- python live test: 1 passed in 0.48s
- rag example: stored 27 chunks in 'rag' / retrieval ok
