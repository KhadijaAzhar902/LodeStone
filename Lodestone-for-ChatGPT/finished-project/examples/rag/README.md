# Question answering over your documents

`rag.py` stores chunks of your Markdown and text files in Lodestone and answers questions with
Claude, citing the chunks it used. Retrieval is hybrid: the question's embedding and its
keywords are searched together and the two rankings are fused, which finds exact terms (names,
error codes) that embeddings alone often miss.

```sh
uv venv --python 3.13 && uv pip install -r requirements.txt

# Embeddings from a local Ollama (ollama pull nomic-embed-text) or any OpenAI-compatible API:
export EMBEDDINGS_URL=http://localhost:11434/v1 EMBEDDINGS_MODEL=nomic-embed-text

python rag.py ingest ../../docs
python rag.py ask "What happens to acknowledged writes if the server crashes?"
```

Claude needs credentials: `ant auth login`, or set `ANTHROPIC_API_KEY`. The model is
`claude-opus-5-5` (set `CLAUDE_MODEL` to change it). Should the model decline a question for
policy reasons, the request is retried on a fallback model chosen by the API.

Without an embedding model or Claude credentials you can still see retrieval work:

```sh
python rag.py --embedder hash ingest ../../docs
python rag.py --embedder hash ask "How do followers catch up?" --no-llm
```

| Variable | Default | |
|---|---|---|
| `LODESTONE_URL` | `http://localhost:7700` | Lodestone node or router |
| `LODESTONE_API_KEY` | | if the server has one |
| `RAG_COLLECTION` | `rag` | collection name |
| `EMBEDDINGS_URL` | `http://localhost:11434/v1` | OpenAI-compatible base URL |
| `EMBEDDINGS_MODEL` | `nomic-embed-text` | |
| `EMBEDDINGS_API_KEY` | | sent as a bearer token |
| `CLAUDE_MODEL` | `claude-opus-5-5` | |
