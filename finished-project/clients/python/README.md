# lodestone-client

Python client for [Lodestone](../../README.md), synchronous and asyncio.

```python
from lodestone_client import Lodestone, Point
from lodestone_client import filters as f

db = Lodestone("http://localhost:7700")  # api_key="..." if the server has one
db.create_collection("docs", dim=384, metric="cosine", text_field="text")
db.upsert("docs", [Point(1, embedding, {"text": "Lodestone stores vectors", "lang": "en"})])

hits = db.search("docs", query_embedding, k=5, filter=f.where(f.match("lang", "en")))
hits = db.hybrid_search("docs", query_embedding, "stores vectors", k=5)
```

`upsert` sends points in batches (1000 by default). Errors from the server raise
`LodestoneError` with `status`, `code` and `message`.

## Development

```sh
uv venv --python 3.13 && uv pip install -e ".[dev]"
.venv/bin/pytest            # unit tests; set LODESTONE_TEST_URL to also run against a server
.venv/bin/ruff check . && .venv/bin/ruff format --check . && .venv/bin/mypy
```
