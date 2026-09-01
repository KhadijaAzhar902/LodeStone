"""Unit tests against a fake transport: request shapes, batching and error handling."""

from __future__ import annotations

import json
from typing import Any

import httpx
import pytest

from lodestone_client import AsyncLodestone, Lodestone, LodestoneError, Point
from lodestone_client import filters as f


class Recorder:
    """A fake server that records requests and answers from a table."""

    def __init__(self, answers: dict[tuple[str, str], Any]) -> None:
        self.answers = answers
        self.requests: list[tuple[str, str, Any]] = []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        body = json.loads(request.content) if request.content else None
        self.requests.append((request.method, request.url.path, body))
        answer = self.answers.get((request.method, request.url.path))
        if answer is None:
            return httpx.Response(404, json={"error": {"code": "not_found", "message": "no such thing"}})
        status, data = answer if isinstance(answer, tuple) else (200, answer)
        return httpx.Response(status, json=data)


def client(rec: Recorder, **kw: Any) -> Lodestone:
    return Lodestone("http://test/", transport=httpx.MockTransport(rec), **kw)


def test_create_collection_body() -> None:
    rec = Recorder({("PUT", "/v1/collections/docs"): (201, {"name": "docs"})})
    client(rec).create_collection("docs", dim=384, metric="cosine", text_field="text", m=32)
    body = {"dim": 384, "metric": "cosine", "text_field": "text", "hnsw": {"m": 32}}
    assert rec.requests == [("PUT", "/v1/collections/docs", body)]


def test_upsert_batches_points_and_dicts() -> None:
    rec = Recorder({("PUT", "/v1/collections/docs/points"): {"upserted": 2, "seq": 1}})
    points: list[Point | dict[str, Any]] = [
        Point(1, [0.1, 0.2], {"t": "a"}),
        {"id": 2, "vector": [0.3, 0.4]},
        Point(3, (0.5, 0.6)),
    ]
    assert client(rec).upsert("docs", points, batch_size=2) == 4
    bodies = [b for _, _, b in rec.requests]
    assert bodies == [
        {"points": [{"id": 1, "vector": [0.1, 0.2], "payload": {"t": "a"}}, {"id": 2, "vector": [0.3, 0.4]}]},
        {"points": [{"id": 3, "vector": [0.5, 0.6]}]},
    ]
    with pytest.raises(ValueError):
        client(rec).upsert("docs", points, batch_size=0)


def test_search_builds_requests_and_parses_hits() -> None:
    hits = {"hits": [{"id": 7, "score": 0.9, "payload": {"lang": "en"}}], "took_ms": 0.4}
    rec = Recorder(
        {
            ("POST", "/v1/collections/docs/search"): hits,
            ("POST", "/v1/collections/docs/search/text"): hits,
            ("POST", "/v1/collections/docs/search/hybrid"): hits,
        }
    )
    db = client(rec)
    flt = f.where(f.match("lang", "en"), must_not=[f.any_of("tag", ["draft"])])
    result = db.search("docs", [1.0, 0.0], k=3, filter=flt, ef=64)
    assert result[0].id == 7 and result[0].payload == {"lang": "en"}
    db.text_search("docs", "rust", k=2)
    db.hybrid_search("docs", [1.0, 0.0], "rust")
    assert rec.requests[0][2] == {
        "k": 3,
        "with_payload": True,
        "vector": [1.0, 0.0],
        "filter": {"must": [{"key": "lang", "match": "en"}], "must_not": [{"key": "tag", "any": ["draft"]}]},
        "ef": 64,
    }
    assert rec.requests[1][2] == {"k": 2, "with_payload": True, "query": "rust"}
    assert rec.requests[2][2]["query"] == "rust" and rec.requests[2][2]["vector"] == [1.0, 0.0]


def test_errors_carry_status_and_code() -> None:
    error = {"error": {"code": "invalid_filter", "message": "bad"}}
    rec = Recorder({("POST", "/v1/collections/docs/search"): (400, error)})
    with pytest.raises(LodestoneError) as e:
        client(rec).search("docs", [1.0])
    assert (e.value.status, e.value.code, e.value.message) == (400, "invalid_filter", "bad")


def test_get_returns_none_for_missing_points_only() -> None:
    rec = Recorder({("GET", "/v1/collections/docs/points/1"): {"id": 1, "vector": [1.0], "payload": None}})
    db = client(rec)
    point = db.get("docs", 1)
    assert point is not None and point.vector == [1.0]
    assert db.get("docs", 2) is None
    rec.answers[("GET", "/v1/collections/docs/points/3")] = (
        404,
        {"error": {"code": "collection_not_found", "message": "x"}},
    )
    with pytest.raises(LodestoneError):
        db.get("docs", 3)


def test_api_key_header() -> None:
    seen: list[str | None] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request.headers.get("authorization"))
        return httpx.Response(200, json={"collections": []})

    Lodestone("http://test", api_key="k1", transport=httpx.MockTransport(handler)).list_collections()
    assert seen == ["Bearer k1"]


def test_filter_helpers() -> None:
    assert f.range("year", gte=2020, lt=2025) == {"key": "year", "range": {"gte": 2020, "lt": 2025}}
    assert f.has_id([1, 2]) == {"has_id": [1, 2]}
    assert f.exists("a", False) == {"key": "a", "exists": False}
    assert f.where(should=[f.match("a", 1)]) == {"should": [{"key": "a", "match": 1}]}
    with pytest.raises(ValueError):
        f.range("year")


async def test_async_client() -> None:
    rec = Recorder(
        {
            ("PUT", "/v1/collections/docs/points"): {"upserted": 1},
            ("POST", "/v1/collections/docs/search"): {"hits": [{"id": 1, "score": 1.0}]},
        }
    )
    async with AsyncLodestone("http://test", transport=httpx.MockTransport(rec)) as db:
        assert await db.upsert("docs", [Point(1, [1.0])]) == 1
        hits = await db.search("docs", [1.0], k=1)
    assert hits[0].id == 1
