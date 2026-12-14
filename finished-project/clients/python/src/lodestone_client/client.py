"""Synchronous and asynchronous clients. Both share request building and response parsing."""

from __future__ import annotations

from collections.abc import Iterable, Sequence
from typing import Any

import httpx

from lodestone_client.types import JSON, CollectionInfo, Hit, LodestoneError, Point

MAX_BATCH = 10_000
PointLike = Point | JSON


def _point_json(p: PointLike) -> JSON:
    return p.to_json() if isinstance(p, Point) else dict(p)


def _batches(points: Iterable[PointLike], size: int) -> Iterable[list[JSON]]:
    if not 1 <= size <= MAX_BATCH:
        raise ValueError(f"batch_size must be between 1 and {MAX_BATCH}")
    batch: list[JSON] = []
    for p in points:
        batch.append(_point_json(p))
        if len(batch) == size:
            yield batch
            batch = []
    if batch:
        yield batch


def _check(resp: httpx.Response) -> Any:
    if resp.is_success:
        return resp.json()
    try:
        err = resp.json()["error"]
        raise LodestoneError(resp.status_code, err["code"], err["message"])
    except (ValueError, KeyError, TypeError):
        raise LodestoneError(resp.status_code, "http_error", resp.text) from None


def _collection_body(
    dim: int, metric: str, text_field: str | None, m: int | None, ef_construction: int | None
) -> JSON:
    body: JSON = {"dim": dim, "metric": metric}
    if text_field:
        body["text_field"] = text_field
    hnsw = {k: v for k, v in (("m", m), ("ef_construction", ef_construction)) if v is not None}
    if hnsw:
        body["hnsw"] = hnsw
    return body


def _search_body(
    vector: Sequence[float] | None,
    query: str | None,
    k: int,
    filter: JSON | None,
    ef: int | None,
    with_payload: bool,
    with_vector: bool = False,
    exact: bool = False,
) -> JSON:
    body: JSON = {"k": k, "with_payload": with_payload}
    if vector is not None:
        body["vector"] = list(vector)
    if query is not None:
        body["query"] = query
    if filter:
        body["filter"] = filter
    if ef is not None:
        body["ef"] = ef
    if with_vector:
        body["with_vector"] = True
    if exact:
        body["exact"] = True
    return body


def _hits(data: JSON) -> list[Hit]:
    return [Hit.from_json(h) for h in data["hits"]]


def _headers(api_key: str | None) -> dict[str, str]:
    return {"Authorization": f"Bearer {api_key}"} if api_key else {}


class Lodestone:
    """Client for one Lodestone node or router.

    >>> db = Lodestone("http://localhost:7700")
    >>> db.create_collection("docs", dim=384, metric="cosine", text_field="text")
    >>> db.upsert("docs", [Point(1, embedding, {"text": "hello"})])
    >>> db.search("docs", query_embedding, k=5)
    """

    def __init__(
        self,
        url: str = "http://localhost:7700",
        *,
        api_key: str | None = None,
        timeout: float = 30.0,
        transport: httpx.BaseTransport | None = None,
    ) -> None:
        self._http = httpx.Client(
            base_url=url.rstrip("/"), headers=_headers(api_key), timeout=timeout, transport=transport
        )

    def close(self) -> None:
        self._http.close()

    def __enter__(self) -> Lodestone:
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()

    def _call(self, method: str, path: str, body: JSON | None = None) -> Any:
        return _check(self._http.request(method, path, json=body))

    def create_collection(
        self,
        name: str,
        *,
        dim: int,
        metric: str = "cosine",
        text_field: str | None = None,
        m: int | None = None,
        ef_construction: int | None = None,
    ) -> None:
        body = _collection_body(dim, metric, text_field, m, ef_construction)
        self._call("PUT", f"/v1/collections/{name}", body)

    def list_collections(self) -> list[JSON]:
        return list(self._call("GET", "/v1/collections")["collections"])

    def collection(self, name: str) -> CollectionInfo:
        return CollectionInfo.from_json(self._call("GET", f"/v1/collections/{name}"))

    def drop_collection(self, name: str) -> None:
        self._call("DELETE", f"/v1/collections/{name}")

    def upsert(self, name: str, points: Iterable[PointLike], *, batch_size: int = 1000) -> int:
        """Inserts or replaces points, in batches. Returns how many were written."""
        total = 0
        for batch in _batches(points, batch_size):
            total += self._call("PUT", f"/v1/collections/{name}/points", {"points": batch})["upserted"]
        return total

    def delete(self, name: str, ids: Iterable[int]) -> int:
        return int(self._call("POST", f"/v1/collections/{name}/points/delete", {"ids": list(ids)})["deleted"])

    def get(self, name: str, id: int) -> Point | None:
        try:
            return Point.from_json(self._call("GET", f"/v1/collections/{name}/points/{id}"))
        except LodestoneError as e:
            if e.status == 404 and e.code == "not_found":
                return None
            raise

    def search(
        self,
        name: str,
        vector: Sequence[float],
        *,
        k: int = 10,
        filter: JSON | None = None,
        ef: int | None = None,
        with_payload: bool = True,
        with_vector: bool = False,
        exact: bool = False,
    ) -> list[Hit]:
        body = _search_body(vector, None, k, filter, ef, with_payload, with_vector, exact)
        return _hits(self._call("POST", f"/v1/collections/{name}/search", body))

    def text_search(
        self, name: str, query: str, *, k: int = 10, filter: JSON | None = None, with_payload: bool = True
    ) -> list[Hit]:
        body = _search_body(None, query, k, filter, None, with_payload)
        return _hits(self._call("POST", f"/v1/collections/{name}/search/text", body))

    def hybrid_search(
        self,
        name: str,
        vector: Sequence[float],
        query: str,
        *,
        k: int = 10,
        filter: JSON | None = None,
        ef: int | None = None,
        with_payload: bool = True,
    ) -> list[Hit]:
        body = _search_body(vector, query, k, filter, ef, with_payload)
        return _hits(self._call("POST", f"/v1/collections/{name}/search/hybrid", body))

    def snapshot(self, name: str) -> None:
        self._call("POST", f"/v1/collections/{name}/snapshot", {})

    def optimize(self, name: str) -> None:
        self._call("POST", f"/v1/collections/{name}/optimize", {})


class AsyncLodestone:
    """The same API as :class:`Lodestone`, for asyncio."""

    def __init__(
        self,
        url: str = "http://localhost:7700",
        *,
        api_key: str | None = None,
        timeout: float = 30.0,
        transport: httpx.AsyncBaseTransport | None = None,
    ) -> None:
        self._http = httpx.AsyncClient(
            base_url=url.rstrip("/"), headers=_headers(api_key), timeout=timeout, transport=transport
        )

    async def aclose(self) -> None:
        await self._http.aclose()

    async def __aenter__(self) -> AsyncLodestone:
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self.aclose()

    async def _call(self, method: str, path: str, body: JSON | None = None) -> Any:
        return _check(await self._http.request(method, path, json=body))

    async def create_collection(
        self,
        name: str,
        *,
        dim: int,
        metric: str = "cosine",
        text_field: str | None = None,
        m: int | None = None,
        ef_construction: int | None = None,
    ) -> None:
        body = _collection_body(dim, metric, text_field, m, ef_construction)
        await self._call("PUT", f"/v1/collections/{name}", body)

    async def collection(self, name: str) -> CollectionInfo:
        return CollectionInfo.from_json(await self._call("GET", f"/v1/collections/{name}"))

    async def drop_collection(self, name: str) -> None:
        await self._call("DELETE", f"/v1/collections/{name}")

    async def upsert(self, name: str, points: Iterable[PointLike], *, batch_size: int = 1000) -> int:
        total = 0
        for batch in _batches(points, batch_size):
            resp = await self._call("PUT", f"/v1/collections/{name}/points", {"points": batch})
            total += resp["upserted"]
        return total

    async def delete(self, name: str, ids: Iterable[int]) -> int:
        resp = await self._call("POST", f"/v1/collections/{name}/points/delete", {"ids": list(ids)})
        return int(resp["deleted"])

    async def search(
        self,
        name: str,
        vector: Sequence[float],
        *,
        k: int = 10,
        filter: JSON | None = None,
        ef: int | None = None,
        with_payload: bool = True,
    ) -> list[Hit]:
        body = _search_body(vector, None, k, filter, ef, with_payload)
        return _hits(await self._call("POST", f"/v1/collections/{name}/search", body))

    async def hybrid_search(
        self,
        name: str,
        vector: Sequence[float],
        query: str,
        *,
        k: int = 10,
        filter: JSON | None = None,
        with_payload: bool = True,
    ) -> list[Hit]:
        body = _search_body(vector, query, k, filter, None, with_payload)
        return _hits(await self._call("POST", f"/v1/collections/{name}/search/hybrid", body))
