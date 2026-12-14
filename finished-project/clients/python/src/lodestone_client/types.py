from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field
from typing import Any

JSON = dict[str, Any]


class LodestoneError(Exception):
    """An error answered by the server, with its HTTP status and error code."""

    def __init__(self, status: int, code: str, message: str) -> None:
        super().__init__(f"{status} {code}: {message}")
        self.status = status
        self.code = code
        self.message = message


@dataclass
class Point:
    id: int
    vector: Sequence[float]
    payload: JSON | None = None

    def to_json(self) -> JSON:
        body: JSON = {"id": self.id, "vector": list(self.vector)}
        if self.payload is not None:
            body["payload"] = self.payload
        return body

    @classmethod
    def from_json(cls, data: JSON) -> Point:
        return cls(id=data["id"], vector=data["vector"], payload=data.get("payload"))


@dataclass
class Hit:
    id: int
    score: float
    payload: JSON | None = None
    vector: list[float] | None = None

    @classmethod
    def from_json(cls, data: JSON) -> Hit:
        return cls(id=data["id"], score=data["score"], payload=data.get("payload"), vector=data.get("vector"))


@dataclass
class CollectionInfo:
    name: str
    points: int
    deleted: int
    dim: int
    metric: str
    text_field: str | None
    seq: int | None = None
    raw: JSON = field(default_factory=dict, repr=False)

    @classmethod
    def from_json(cls, data: JSON) -> CollectionInfo:
        config = data["config"]
        return cls(
            name=data["name"],
            points=data["points"],
            deleted=data.get("deleted", 0),
            dim=config["dim"],
            metric=config["metric"],
            text_field=config.get("text_field"),
            seq=data.get("seq"),
            raw=data,
        )
