"""Helpers that build filter JSON.

from lodestone_client import filters as f
f.where(f.match("lang", "en"), f.range("year", gte=2020), must_not=[f.any_of("tag", ["draft"])])
"""

from __future__ import annotations

from collections.abc import Iterable, Sequence
from typing import Any

Condition = dict[str, Any]
Scalar = str | int | float | bool


def match(key: str, value: Scalar) -> Condition:
    return {"key": key, "match": value}


def any_of(key: str, values: Sequence[Scalar]) -> Condition:
    return {"key": key, "any": list(values)}


def range(
    key: str,
    *,
    gt: float | None = None,
    gte: float | None = None,
    lt: float | None = None,
    lte: float | None = None,
) -> Condition:
    bounds = {name: v for name, v in (("gt", gt), ("gte", gte), ("lt", lt), ("lte", lte)) if v is not None}
    if not bounds:
        raise ValueError("range needs at least one bound")
    return {"key": key, "range": bounds}


def exists(key: str, present: bool = True) -> Condition:
    return {"key": key, "exists": present}


def has_id(ids: Iterable[int]) -> Condition:
    return {"has_id": list(ids)}


def where(
    *must: Condition,
    should: Sequence[Condition] = (),
    must_not: Sequence[Condition] = (),
) -> Condition:
    """A filter: every `must` condition, none of `must_not`, and one of `should` if given."""
    out: Condition = {}
    if must:
        out["must"] = list(must)
    if should:
        out["should"] = list(should)
    if must_not:
        out["must_not"] = list(must_not)
    return out
