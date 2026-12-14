# HTTP API

All bodies are JSON. With `LODESTONE_API_KEY` set, every `/v1` and `/internal` request needs
`Authorization: Bearer <key>`; `/healthz`, `/readyz` and `/metrics` stay open. Errors look like:

```json
{"error": {"code": "invalid_filter", "message": "invalid filter: unknown test \"like\" on \"lang\"; use match, any, range or exists"}}
```

| Code | Status | |
|---|---|---|
| `invalid_request` | 400 | wrong dimensions, zero vector with cosine, bad `k`, oversized payload |
| `invalid_filter` | 400 | the filter cannot be parsed |
| `no_text_index` | 400 | keyword or hybrid search on a collection without `text_field` |
| `invalid_json` | 400/422 | malformed body or unknown fields |
| `unauthorized` | 401 | missing or wrong API key |
| `collection_not_found`, `not_found` | 404 | |
| `collection_exists` | 409 | |
| `read_only` | 409 | write sent to a follower (the message names the leader) |
| `body_too_large` | 413 | above `LODESTONE_MAX_BODY_MB` |
| `shard_error`, `shard_unavailable` | from the shard, or 502 | router only |

## Collections

```http
PUT /v1/collections/{name}
{"dim": 384, "metric": "cosine", "text_field": "text", "hnsw": {"m": 16, "ef_construction": 200}}
```

`metric` is `cosine`, `dot` or `l2`. `text_field` (optional) names the payload field indexed for
keyword search. `hnsw` is optional; `m` (2-128) is links per node, `ef_construction` (m-4096) the
candidate list while inserting. Names: 1-64 letters, digits, `_` or `-`. Answers `201`.

```http
GET    /v1/collections            → {"collections": [{"name", "points", "dim", "metric"}]}
GET    /v1/collections/{name}     → {"name", "points", "deleted", "text_documents", "config", "memory_bytes", "seq", "snapshot_seq", "wal_bytes"}
DELETE /v1/collections/{name}     → {"dropped": name}
```

`deleted` counts old versions of updated or deleted points kept until `optimize`. `memory_bytes`
estimates the memory held by vectors, graph links and ids; payload contents and the keyword index
are not counted.

## Points

```http
PUT /v1/collections/{name}/points
{"points": [{"id": 1, "vector": [0.1, 0.2, ...], "payload": {"text": "...", "lang": "en"}}]}
→ {"seq": 12, "upserted": 1}
```

Ids are unsigned 64-bit integers; an existing id is replaced. A batch is validated completely
before anything is written: it is applied entirely or not at all. At most 10,000 points.

```http
POST /v1/collections/{name}/points/delete   {"ids": [1, 2]}   → {"seq": 13, "deleted": 2}
GET  /v1/collections/{name}/points/{id}                        → {"id", "vector", "payload"}
```

Cosine collections return the stored, normalised vector.

## Search

```http
POST /v1/collections/{name}/search
{"vector": [...], "k": 10, "ef": 128, "filter": {...}, "with_payload": true, "with_vector": false, "exact": false}
→ {"hits": [{"id": 7, "score": 0.93, "payload": {...}}], "took_ms": 0.41}
```

`k` 1-1000 (default 10). `ef` (default 128, at least `k`) trades speed for recall. `exact: true`
compares with every point, which is slow but useful for measuring recall.

```http
POST /v1/collections/{name}/search/text     {"query": "snapshot recovery", "k": 10, "filter": {...}, "with_payload": true}
POST /v1/collections/{name}/search/hybrid   {"vector": [...], "query": "snapshot recovery", "k": 10, "ef": 128, "filter": {...}, "with_payload": true}
```

Text scores are BM25; hybrid scores are reciprocal-rank-fusion values (higher is better, not
comparable with the other two).

### Filters

```json
{
  "must":     [{"key": "lang", "match": "en"}, {"key": "year", "range": {"gte": 2020, "lt": 2025}}],
  "must_not": [{"key": "tags", "any": ["draft", "spam"]}],
  "should":   [{"key": "meta.stars", "range": {"gt": 100}}, {"has_id": [1, 2, 3]}]
}
```

* `must`: all hold. `must_not`: none holds. `should`: if present, at least one holds.
* Tests: `match` (string, number or boolean; numbers compare by value), `any` (a list),
  `range` (`gt`, `gte`, `lt`, `lte`), `exists` (`true`/`false`; `null` counts as absent).
* `has_id` matches point ids. A condition without `key` or `has_id` is a nested filter.
* Keys are dotted paths into nested objects (`meta.stars`). Reaching an array, the test passes if
  any element passes.

## Maintenance

```http
POST /v1/collections/{name}/snapshot   → {"seq": 812}
POST /v1/collections/{name}/optimize   → {"points", "deleted": 0, ...}
```

## Operations

```http
GET /healthz   → "ok" (the process is up)
GET /readyz    → 200 {"ready": true, "role": "leader"}; a follower answers 503 until its first full catch-up;
                 a router answers 503 if any shard is not ready
GET /metrics   → Prometheus text format
```

## Internal (followers)

```http
GET /internal/catalog                                    → {"collections": [{"name", "config"}]}
GET /internal/collections/{name}/wal?after=N&max_bytes=M → raw log frames after sequence N; header x-lodestone-seq; 410 if compacted
GET /internal/collections/{name}/snapshot                → snapshot bytes
```
