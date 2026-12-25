# Roadmap

Piramid is a single-binary LLM inference engine and vector database in Rust and CUDA. The goal is
fast, low-memory RAG on one GPU using unmodified open checkpoints (starting with Qwen2 and Qwen3),
sharing one process and one memory budget across weights, KV cache, and vectors.

Every change starts from a measured bottleneck and reports latency, throughput, memory use, and
output quality on fixed workloads.

## v0.3: Custom Rust + CUDA backend

- [ ] Replace Candle with a custom safetensors loader, CPU reference pass, and CUDA kernels for
      Qwen2 and Qwen3, verified against HuggingFace logits.
- [ ] Add paged GQA attention and fix GPU transfer stalls so decode approaches memory-bandwidth
      limits.
- [ ] Keep collection vectors resident on the GPU across queries instead of uploading per search.
- [ ] Add quantized GPU vector search and report recall vs. speedup against exact scan.

## v0.4: Measured baseline

- [ ] Profile TTFT, decode tok/s, peak VRAM, and retrieval latency with Nsight against `llama.cpp`
      and `vLLM`.
- [ ] Make RAG prompt layout prefix-cache friendly and upgrade KV eviction beyond plain LRU.
- [ ] Benchmark end-to-end RAG across HotpotQA, MuSiQue, 2WikiMultiHopQA, and Natural Questions,
      and publish reproducible numbers in the README.

## v0.5: Serving parity and KV compression

- [ ] Reach full serving parity on `piramid serve` for unmodified models.
- [ ] Evaluate KV-cache quantization (checking both accuracy and reasoning quality).
- [ ] Batch in-process embeddings so ingestion does not stall live queries.
- [ ] Trim the website and docs to match what is actually shipped.

## v0.6: Document KV reuse and overlapped retrieval

- [ ] Reuse precomputed document KV across arbitrary retrieval order without retraining the model.
- [ ] Overlap vector retrieval with model compute on a separate CUDA stream.
- [ ] Test mid-generation retrieval through the forward hook against retrieve-before-prefill at
      equal token budget (and publish negative results if overhead wins).
- [ ] Enforce one GPU scheduler and memory budget across weights, live KV, document KV, and
      vectors.

## v0.7+: Long-context KV indexing and kernel fusion

- [ ] Index the model's own KV cache when high batch or long context exceeds VRAM.
- [ ] Fuse retrieval and attention launches where profiling shows a real speedup.
- [ ] Run end-to-end half precision without hot-path upcasting.

## Out of scope

- Graph vector indexes such as HNSW
- Multi-node clustering, sharding, and cluster routing
- Near-duplicate search
- General-purpose vector DB features beyond durable collections with exact and IVF search
