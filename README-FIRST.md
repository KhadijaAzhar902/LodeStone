# Lodestone: read this first

This zip holds a finished project, **Lodestone**, and the plan for building its git history one
commit at a time. The owner makes every commit and push personally, on the dates in
`COMMIT-SCHEDULE.md` (September to December). Dates have no year; the owner picks it.

## What Lodestone is

A vector search engine written in Rust, with a REST API.

- **Engine:** HNSW index (cosine, dot product, L2), payload filters applied during the graph
  search with an exact scan for very selective filters, BM25 keyword search and hybrid search
  with reciprocal rank fusion.
- **Durability:** write-ahead log with checksummed frames (torn writes are cut off on start),
  snapshots, log compaction and online index rebuilds; a crash test kills the server mid-write
  and checks that every acknowledged write survives.
- **Scaling out:** read-only followers that copy a leader's log, and a router that shards
  collections by point id and merges search results.
- **Around it:** Prometheus metrics, optional API key, Docker image and Compose setup, a Python
  client (sync and asyncio), a RAG example using Claude, and benchmarks on SIFT1M.

## What is in this zip

| Path | What it is |
|---|---|
| `COMMIT-SCHEDULE.md` | 40 commits: date (no year), patch number, commit title. One commit per date. |
| `PLAN.md` | The same schedule with the exact PowerShell commands for every patch. |
| `AGENT-INSTRUCTIONS.md` | Rules and daily routine for an assistant committing on the owner's behalf. |
| `patches/0001-...patch` ... `patches/0040-...patch` | One git patch per commit, applied strictly in number order. The header holds the title (Subject line, after `[PATCH NNNN/0040]`), the date, and the body. |
| `states.json` | Machine-readable index: number, file, title, body, date, expected git tree. |
| `apply-next.ps1` | Optional PowerShell helper: applies the next patch and runs the tests. It never commits. |
| `validation/REPORT.md` | The checks every patch passed. |
| `finished-project/` | The complete final project. Applying all patches in order reproduces it exactly. |

## How the history is built

In a new, empty git repository (`git init -b main`, `git config core.autocrlf false`), for each row
of `COMMIT-SCHEDULE.md` in order:

```powershell
git apply --check patches\NNNN-....patch
git apply --whitespace=nowarn patches\NNNN-....patch
git add -A
git commit -m "<commit title>" -m "<body, if the patch has one>"
git push
```

## Status

- All 40 patches were applied in order to an empty repository and checked after each one: the
  files match the plan exactly; Rust: `cargo fmt --check`, clippy with warnings as errors, and the
  whole test suite (including integration tests that start real servers, kill them mid-write,
  replicate and shard); Python 3.13: ruff, ruff format, mypy --strict, pytest. After the last
  patch the Python client's live test passed against a real server and the RAG example ingested
  and searched the docs.
- Benchmark numbers (SIFT1M and synthetic data on a laptop CPU) are in `docs/benchmarks.md`.
- The Claude call in the RAG example was not run (it needs the owner's credentials); its
  retrieval part was.

## Rules for anyone helping

- Do not change patches, code or titles; apply them as they are, in order.
- No co-author or AI attribution lines in commit messages.
- The owner commits and pushes; you only explain or prepare.
