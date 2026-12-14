# Changelog

## 0.1.0

First release.

* HNSW index with cosine, dot product and L2 distance, exact search for checking recall.
* Payload filters (`must`, `should`, `must_not`; match, any, range, exists, has_id) applied
  during graph search; very selective filters scan the matching points exactly.
* BM25 keyword search and hybrid search with reciprocal rank fusion.
* Write-ahead log with checksummed frames, snapshots, log compaction and `optimize`.
* REST API with an optional API key, Prometheus metrics and health checks.
* Followers that copy a leader's log; a router that shards collections by point id.
* Python client (sync and asyncio), a RAG example, Docker image and Compose setup.
* Benchmarks on SIFT1M and synthetic data in [docs/benchmarks.md](docs/benchmarks.md).
