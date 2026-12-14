# Lodestone commit schedule

40 commits, September to December, one commit per date, in this order. Dates
have no year on purpose: the owner picks the year.

| Date | Patch | Commit title |
|---|---|---|
| 1 September | 0001 | Start the Lodestone workspace with the distance functions |
| 2 September | 0002 | Add the HNSW index |
| 3 September | 0003 | Add payload filters |
| 4 September | 0004 | Add collections: upsert, delete, get and filtered search |
| 6 September | 0005 | Scan very selective filters exactly instead of walking the graph |
| 8 September | 0006 | Add a BM25 keyword index |
| 12 September | 0007 | Add keyword and hybrid search to collections |
| 16 September | 0008 | Add checksummed binary encoding helpers |
| 17 September | 0009 | Write and read collection snapshots |
| 19 September | 0010 | Add the write-ahead log |
| 21 September | 0011 | Add the durable engine: collections on disk with log replay |
| 26 September | 0012 | Add optimize: rebuild the index without deleted entries |
| 29 September | 0013 | Add the ann benchmark |
| 2 October | 0014 | Add the HTTP server |
| 5 October | 0015 | Expose Prometheus metrics |
| 7 October | 0016 | Protect the API with an optional key |
| 8 October | 0017 | Add periodic fsync and automatic snapshots |
| 10 October | 0018 | Test that acknowledged writes survive hard kills |
| 14 October | 0019 | Fix filter errors being reported as invalid JSON |
| 15 October | 0020 | Let a follower read the log and snapshots of a collection |
| 18 October | 0021 | Add internal endpoints for replication |
| 19 October | 0022 | Add read-only followers that replicate a leader |
| 20 October | 0023 | Add a router that shards collections across nodes |
| 23 October | 0024 | Add a healthcheck command and --version |
| 24 October | 0025 | Add a Dockerfile |
| 28 October | 0026 | Add a Compose setup with replication, sharding and Prometheus |
| 31 October | 0027 | Add CI |
| 4 November | 0028 | Add a Python client |
| 6 November | 0029 | Add an asyncio client |
| 7 November | 0030 | Run the Python client's checks in CI against a real server |
| 8 November | 0031 | Add an HTTP load test to the benchmark tool |
| 9 November | 0032 | Add a retrieval-augmented generation example |
| 11 November | 0033 | Document the architecture |
| 12 November | 0034 | Document the REST API |
| 17 November | 0035 | Document operations |
| 23 November | 0036 | Report approximate memory per collection |
| 26 November | 0037 | Measure multi-threaded throughput over a fixed time |
| 1 December | 0038 | Add benchmark results |
| 11 December | 0039 | Write the README |
| 14 December | 0040 | Release 0.1.0 |
