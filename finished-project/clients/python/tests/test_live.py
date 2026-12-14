"""End-to-end test against a running server. Set LODESTONE_TEST_URL to run it."""

from __future__ import annotations

import math
import os
import uuid

import pytest

from lodestone_client import Lodestone, Point
from lodestone_client import filters as f

URL = os.environ.get("LODESTONE_TEST_URL")
pytestmark = pytest.mark.skipif(not URL, reason="LODESTONE_TEST_URL is not set")


def test_round_trip() -> None:
    assert URL is not None
    name = f"py-{uuid.uuid4().hex[:8]}"
    with Lodestone(URL) as db:
        db.create_collection(name, dim=2, metric="cosine", text_field="text")
        try:
            points = [
                Point(i, [math.cos(i / 10), math.sin(i / 10)], {"text": f"note {i}", "even": i % 2 == 0})
                for i in range(200)
            ]
            assert db.upsert(name, points, batch_size=64) == 200
            hits = db.search(name, [math.cos(0.5), math.sin(0.5)], k=3)
            assert hits[0].id == 5
            even = db.search(name, [math.cos(0.5), math.sin(0.5)], k=3, filter=f.where(f.match("even", True)))
            assert all(h.payload and h.payload["even"] for h in even)
            assert db.text_search(name, "note 42", k=1)[0].id == 42
            assert db.hybrid_search(name, [math.cos(4.2), math.sin(4.2)], "note 42", k=1)[0].id == 42
            assert db.delete(name, [5, 6]) == 2
            assert db.get(name, 5) is None
            info = db.collection(name)
            assert (info.points, info.dim, info.metric, info.text_field) == (198, 2, "cosine", "text")
        finally:
            db.drop_collection(name)
