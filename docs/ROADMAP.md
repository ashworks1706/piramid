# Roadmap

## Direction

Piramid is a retrieval-native LLM inference engine in Rust and CUDA with a built-in durable
vector database. The runtime owns model execution, KV-cache management, scheduling, and serving.
The database owns durable collections, document lifecycle, exact and IVF vector search, and
metadata filtering, sharing one process and one GPU memory budget. Each remains useful
independently.

Work starts from a measured bottleneck. Report latency, throughput, peak memory, and resource cost
on a fixed workload; include output quality and retrieval quality when a change can affect them.
Use supported unmodified Qwen2 and Qwen3 checkpoints as the baseline. A custom trained model is not
a dependency of the runtime roadmap.

## Retrieval during generation: an experiment

Today generation retrieves passages before prefill. A forward-pass hook exists, but its current
implementation is a no-op. Retrieving during generation is planned work, not a shipped capability.

The experiment asks whether keeping retrieval and generation in one process, with shared access
to device resources, can improve quality or resource use over retrieval before prefill. The
RetrievalHook seam permits alternative integration mechanisms without selecting one in advance.

Compare with retrieval-before-prefill using the same checkpoint, corpus, tasks, and stated token,
memory, and compute budgets. Report retrieval overhead, generation performance, and answer quality.
Reject a mechanism if overhead erases its benefit or quality does not hold. Publish negative results.

Model modifications or targeted training are optional parts of a specific integration experiment.
General model architecture and pretraining research are outside the runtime roadmap.

## v0.3.0: custom Rust + CUDA backend and GPU-resident retrieval

Replace the removed Candle backend with a custom Rust and CUDA `DecoderModel` implementation for
unmodified Qwen2 and Qwen3 checkpoints, and eliminate per-query GPU transfer stalls.

- [ ] implement a zero-`unsafe` safetensors loader (single and sharded) and Qwen2/Qwen3 weight store
- [ ] build a pure-Rust `f32` CPU reference `DecoderModel` (RMSNorm, RoPE, SwiGLU, paged KV, GQA)
      and wire `InferenceManager::load` + the in-process `piramid` embedder to parity with
      `pre-candle-removal`
- [ ] build custom Ada Lovelace (`sm89`) and Ampere+ CUDA kernels: warp-per-row decode GEMV with
      coalesced shared-memory transpose, cuBLAS/Tensor Core prefill, fused RMSNorm/RoPE/SwiGLU,
      GQA-fused paged attention (`FlashInfer`/`FlashAttention-2` `sm89` template), and aligned TopK
      sampling, verified against HuggingFace layer-by-layer reference logits
- [ ] remove synchronous stream and context stalls in `cudarc.rs`, keep collection vector slabs
      resident on the GPU across queries, and fix uncoalesced warp reads in `distance.cu`
- [ ] quantize GPU-resident vectors and evaluate SOAR spilling over IVF `u32` partition lists,
      reporting recall against exact scan alongside speedup; implement or drop unimplemented
      quantization config keys

## v0.4.0: the integrated baseline

One model, one GPU, measured end to end against external engines (`llama.cpp` / `vLLM`) with
hardware profiling (`nsys` / `ncu`).

- [ ] report TTFT, decode tokens/sec, peak VRAM, and retrieval latency as metrics, graphed in the
      device view
- [ ] place static instructions ahead of retrieved passages and queries so prefix sharing is not
      broken on token 1; upgrade prefix eviction to parameter-free GreedyDual-Size priority with
      partial terminal block retention
- [ ] pin a verified SHA256 in `scripts/fetch-bench-dataset.sh` and run `bench-rag` on MuSiQue,
      2WikiMultiHopQA, Natural Questions, and HotpotQA, including a prefix-cached control where the
      corpus fits
- [ ] publish reproducible latency, throughput, roofline, and quality results on the README

## v0.5.0: `piramid serve` at parity

Retrieval and generation in one process with unmodified Qwen2 and Qwen3 checkpoints, matching or
beating the `pre-candle-removal` baseline.

- [ ] evaluate KV-cache quantization (FP8 `e4m3` and on-chip lattice quantization) using KL
      divergence, long-context benchmarks, and reasoning repetition forensics, keeping softmax in
      FP32
- [ ] add batched scheduling for the in-process embedder so bulk ingestion and interactive RAG
      queries do not contend
- [ ] cut the website copy down to what the runtime actually ships

## v0.6.0: non-prefix doc KV reuse and overlapped retrieval

- [ ] implement training-free non-prefix document KV reuse on unmodified checkpoints using chunk
      boundary sink clearing (EPIC) and fused-kernel query-aware selective recomputation
      (ProphetKV), measuring real PCIe vs VRAM crossover curves
- [ ] run retrieval on its own CUDA stream overlapped with model compute
- [ ] retrieve at block boundaries through `RetrievalHook`, measured against the v0.5 baseline at
      equal token budget
- [ ] add a unified GPU scheduler dividing VRAM across weights, live KV, document KV, and vector
      slabs under load, surfaced in the device view
- [ ] measure grounding (RAGTruth, FaithEval, FACTS Grounding) and long context (RULER, LongBench
      v2, HELMET) against the v0.5 baseline

## v0.7.0+: long-context KV indexing and beyond

- [ ] attention-aware KV indexing (mean-centered segmented spherical k-means with GPU centroid
      estimation and a GPU LRU block cache), gated strictly to high-batch or VRAM-exhausted regimes
      where it beats dense GPU attention
- [ ] fuse retrieval and attention into fewer launches once profiling proves a net speedup
- [ ] half precision end to end with no hot-path upcasting
- [ ] evaluate block-diffusion decoding if a suitable model and causal-compatible cache emerge

## Unscheduled

- [ ] behind a reverse proxy every client shares one rate-limit bucket; forwarded headers are not
      read
- [ ] `/api/readyz` is unauthenticated and names the data directory and every collection
- [ ] requests still running when the drain timeout expires continue after shutdown begins
- [ ] bincode is unmaintained upstream at every version (RUSTSEC-2025-0141); moving off it is a
      format change
- [ ] the embedding token total counts a provider that reports no usage as zero tokens
- [ ] the MSRV is not checked in CI against the new dependencies
- [ ] `/api/collections` and `/api/metrics` list open collections only, while `/api/readyz` also
      lists collections on disk; after a restart the list is empty until something opens them
- [ ] about sixteen error variants are never constructed
- [ ] `model::embeddings` and `core::observability` re-export other modules' items, against the
      one-canonical-path rule
- [ ] `RetrievalHook` can only change hidden states: `join` has no way to return passages for the
      driver to place in the KV cache, and `RetrievalRequest` carries token ids but no text to embed
- [ ] the device hidden state handed to a hook is a converted f32 copy when the weights are not f32,
      written back after the hook returns
- [ ] a CUDA pairwise score that fails returns NaN, because `DistanceKernels` pairwise methods are
      infallible
- [ ] `/api/generate` retrieval formats passages one fixed way, in a system message or before a raw
      prompt; there is no template setting
- [ ] a collection written by Piramid 0.2 is refused at open and has to be re-ingested; its
      `.vecindex.db` file stays on disk until the collection is deleted

## Out of scope

- graph index families such as HNSW
- multi-node clustering, distributed sharding, and cluster routing
- near-duplicate search
- vector database features beyond durable collections with exact and IVF search
