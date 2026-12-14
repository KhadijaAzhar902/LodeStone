"""Ask questions about your own documents: Lodestone retrieves, Claude answers with citations.

    python rag.py ingest ./docs              # chunk, embed and store every .md and .txt file
    python rag.py ask "How do snapshots work?"

Embeddings come from any OpenAI-compatible /embeddings endpoint (Ollama, LM Studio, vLLM,
OpenAI...), set with EMBEDDINGS_URL, EMBEDDINGS_MODEL and EMBEDDINGS_API_KEY. `--embedder hash`
uses a local bag-of-words hash instead, which needs no model (fine for trying it out, poor for
real retrieval). Answers come from Claude; `ask --no-llm` only prints what was retrieved.
"""

from __future__ import annotations

import argparse
import hashlib
import math
import os
import re
import sys
from collections.abc import Iterable, Iterator
from pathlib import Path

import httpx

from lodestone_client import Lodestone, LodestoneError, Point

COLLECTION = os.environ.get("RAG_COLLECTION", "rag")
CHUNK_CHARS = 1200
HASH_DIM = 512
CLAUDE_MODEL = os.environ.get("CLAUDE_MODEL", "claude-opus-5-5")

SYSTEM = """You answer questions using only the numbered sources provided by the user.
Cite the sources you rely on like [2]. If the sources do not contain the answer, say so plainly
instead of guessing. Keep answers short and concrete."""


def chunks(text: str) -> Iterator[str]:
    """Paragraphs packed into chunks of about CHUNK_CHARS, overlapping by one paragraph."""
    paragraphs = [p.strip() for p in re.split(r"\n\s*\n", text) if p.strip()]
    current: list[str] = []
    for p in paragraphs:
        if current and sum(len(c) for c in current) + len(p) > CHUNK_CHARS:
            yield "\n\n".join(current)
            current = current[-1:]  # overlap keeps context across the boundary
        current.append(p)
    if current:
        yield "\n\n".join(current)


def point_id(source: str, index: int) -> int:
    """Stable id, so ingesting a file again replaces its chunks instead of duplicating them."""
    digest = hashlib.blake2b(f"{source}#{index}".encode(), digest_size=8).digest()
    return int.from_bytes(digest, "little") >> 1  # fits in a JSON-safe signed range too


class Embedder:
    def __init__(self, kind: str) -> None:
        self.kind = kind
        self.url = os.environ.get("EMBEDDINGS_URL", "http://localhost:11434/v1").rstrip("/")
        self.model = os.environ.get("EMBEDDINGS_MODEL", "nomic-embed-text")
        key = os.environ.get("EMBEDDINGS_API_KEY")
        self.http = httpx.Client(timeout=120, headers={"Authorization": f"Bearer {key}"} if key else {})

    def embed(self, texts: list[str]) -> list[list[float]]:
        if self.kind == "hash":
            return [hash_embedding(t) for t in texts]
        resp = self.http.post(f"{self.url}/embeddings", json={"model": self.model, "input": texts})
        resp.raise_for_status()
        data = sorted(resp.json()["data"], key=lambda d: d["index"])
        return [d["embedding"] for d in data]


def hash_embedding(text: str) -> list[float]:
    v = [0.0] * HASH_DIM
    for token in re.findall(r"\w+", text.lower()):
        h = int.from_bytes(hashlib.blake2b(token.encode(), digest_size=4).digest(), "little")
        v[h % HASH_DIM] += 1.0 if h & 1 << 31 else -1.0
    norm = math.sqrt(sum(x * x for x in v)) or 1.0
    return [x / norm for x in v]


def batched(items: list[Point], size: int) -> Iterable[list[Point]]:
    for i in range(0, len(items), size):
        yield items[i : i + size]


def ingest(db: Lodestone, embedder: Embedder, folder: Path) -> None:
    files = sorted(p for p in folder.rglob("*") if p.suffix.lower() in {".md", ".txt"} and p.is_file())
    if not files:
        sys.exit(f"no .md or .txt files under {folder}")
    pending: list[Point] = []
    for f in files:
        source = f.relative_to(folder).as_posix()
        for i, chunk in enumerate(chunks(f.read_text(encoding="utf-8", errors="replace"))):
            pending.append(Point(point_id(source, i), [], {"text": chunk, "source": source, "chunk": i}))
    print(f"{len(files)} files, {len(pending)} chunks")
    stored = 0
    for batch in batched(pending, 64):
        vectors = embedder.embed([p.payload["text"] for p in batch if p.payload])
        for p, v in zip(batch, vectors, strict=True):
            p.vector = v
        if stored == 0:
            try:
                db.create_collection(COLLECTION, dim=len(vectors[0]), metric="cosine", text_field="text")
                print(f"created collection {COLLECTION!r} ({len(vectors[0])} dims)")
            except LodestoneError as e:
                if e.code != "collection_exists":
                    raise
        stored += db.upsert(COLLECTION, batch)
        print(f"  stored {stored}/{len(pending)}", end="\r")
    print(f"\nstored {stored} chunks in {COLLECTION!r}")


def retrieve(db: Lodestone, embedder: Embedder, question: str, k: int) -> list[dict[str, object]]:
    vector = embedder.embed([question])[0]
    hits = db.hybrid_search(COLLECTION, vector, question, k=k)
    return [h.payload for h in hits if h.payload]


def ask(db: Lodestone, embedder: Embedder, question: str, k: int, use_llm: bool) -> None:
    sources = retrieve(db, embedder, question, k)
    if not sources:
        sys.exit("nothing retrieved; ingest some documents first")
    context = "\n\n".join(f"[{i}] ({s['source']})\n{s['text']}" for i, s in enumerate(sources, 1))
    if not use_llm:
        print(context)
        return

    import anthropic  # only needed for answers

    client = anthropic.Anthropic()  # credentials: `ant auth login`, or ANTHROPIC_API_KEY
    # Fallback to another model only on a policy decline; technical errors raise as usual.
    with client.beta.messages.stream(
        model=CLAUDE_MODEL,
        max_tokens=4096,
        betas=["server-side-fallback-2026-07-01"],
        fallbacks="default",
        thinking={"type": "adaptive"},
        output_config={"effort": "medium"},
        system=SYSTEM,
        messages=[{"role": "user", "content": f"Sources:\n\n{context}\n\nQuestion: {question}"}],
    ) as stream:
        for text in stream.text_stream:
            print(text, end="", flush=True)
        final = stream.get_final_message()
    print()
    if final.stop_reason == "refusal":
        print("[the model declined to answer this question]")
    print("\nSources: " + ", ".join(f"[{i}] {s['source']}" for i, s in enumerate(sources, 1)))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--url", default=os.environ.get("LODESTONE_URL", "http://localhost:7700"))
    parser.add_argument("--embedder", choices=["api", "hash"], default="api")
    sub = parser.add_subparsers(dest="command", required=True)
    p_ingest = sub.add_parser("ingest", help="chunk, embed and store documents")
    p_ingest.add_argument("folder", type=Path)
    p_ask = sub.add_parser("ask", help="answer a question from the stored documents")
    p_ask.add_argument("question")
    p_ask.add_argument("-k", type=int, default=6, help="chunks to retrieve")
    p_ask.add_argument("--no-llm", action="store_true", help="print the retrieved chunks only")
    args = parser.parse_args()

    embedder = Embedder(args.embedder)
    with Lodestone(args.url, api_key=os.environ.get("LODESTONE_API_KEY")) as db:
        if args.command == "ingest":
            ingest(db, embedder, args.folder)
        else:
            ask(db, embedder, args.question, args.k, not args.no_llm)


if __name__ == "__main__":
    main()
