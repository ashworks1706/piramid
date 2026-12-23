<p align="center">
    <img width="160" alt="Piramid" src="apps/website/public/logo_dark.png" />
</p>

<h1 align="center">Piramid</h1>

Piramid is a retrieval-native LLM inference engine in Rust and CUDA with a built-in durable vector
database.

The runtime owns model execution, paged KV-cache management, continuous batching, and HTTP serving
under one GPU memory budget. The database stores documents, embeddings, and metadata in durable
collections with exact or IVF vector search, range search, and metadata filtering. Collections
remain searchable with no generation model loaded.

## Status and direction

- **Implemented:** persistent collections (WAL, mmap, checkpoints, compaction), exact and IVF vector
  search on CPU or CUDA, range search, OpenAI and Ollama embedding providers, HTTP API (`/api` and
  OpenAI-compatible `/v1`), and the pure-Rust inference shell (`DecoderModel` trait, paged
  `BlockAllocator` with prefix sharing, continuous-batching `Scheduler`, `JsonTokenizer`, chat
  templates, and sampling).
- **In progress (`dev/custom-backend`):** replacing the removed Candle backend with a custom Rust
  and CUDA `DecoderModel` for unmodified Qwen2 and Qwen3 checkpoints (zero-`unsafe` safetensors
  loader, CPU reference pass, Ada `sm89`+ CUDA kernels, and GQA-fused paged attention). The
  previous working Candle backend stays on `main` and tag `pre-candle-removal` until this branch
  reaches full parity.
- **Experimental direction:** non-prefix document KV reuse and overlapped retrieval during
  generation through `RetrievalHook` (currently a no-op). See [the roadmap](docs/ROADMAP.md).

Piramid targets unmodified off-the-shelf checkpoints. It does not require a project-specific model.

## Quickstart

```bash
cargo install --path apps/cli --locked --features gpu-cuda   # or drop --features gpu-cuda for CPU
```

`piramid.yaml` (collections and search; local generation returns `unavailable` on
`dev/custom-backend` until the custom backend lands):

```yaml
startup:
  hardware:
    profile: gpu
  embedding:
    provider: openai
    model: text-embedding-3-small

runtime:
  execution: gpu
```

```bash
export OPENAI_API_KEY=...
piramid serve --config piramid.yaml          # 127.0.0.1:6333

curl -X POST localhost:6333/api/collections/docs/embed -H 'Content-Type: application/json' \
  -d '{"texts": ["Compaction rewrites the record store without deleted documents."]}'

curl -X POST localhost:6333/api/collections/docs/search/text -H 'Content-Type: application/json' \
  -d '{"query": "What happens to deleted documents?", "k": 2}'
```

## Docs

| | |
|---|---|
| [User docs](apps/website/content/docs/) | install, configuration, providers, HTTP API, console; served at [piramiddb.com/docs](https://piramiddb.com/docs) |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | crates, seams, request flows, KV cache, durability |
| [docs/ROADMAP.md](docs/ROADMAP.md) | direction, milestones, what is out of scope |
| [docs/SETUP.md](docs/SETUP.md) | contributor setup, tests, benchmarks, PR rules |
| [docs/decisions/](docs/decisions/) | why the shape is what it is |
| [apps/sdk/python](apps/sdk/python) | the Python client, `pip install piramid` |
| [config.example.yaml](config.example.yaml) | every setting at its default |

## Development

```bash
just bootstrap   # .env, git hooks, dependencies
just check       # the gate: fmt, clippy, tests, layering, website
just cli         # the console, plus a units view over the repo
```

## License

Proprietary. All rights reserved; see [LICENSE](LICENSE).
