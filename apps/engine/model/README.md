# piramid-model

Model execution, the seam retrieval enters it through, and the providers that feed it.

`inference` defines the decoder execution shell: a driver that
runs one decoder layer at a time and calls the retrieval hook between them, a paged KV cache with
prefix sharing, a scheduler with continuous batching, chunked prefill and preemption by recompute,
sampling, the checkpoint's chat template, and streamed detokenization. `InferenceManager` loads a
model from configuration and hands out streamed generations once a decoder backend is wired in.

`fusion` is the `RetrievalHook` seam. `HiddenState` is either a host slice or a
`DeviceBuffer`, so fusing into device memory needs no host round trip, and `launch` is separate
from `join` so retrieval can run on its own stream while the model computes.

`embeddings` turns text into vectors. Two remote providers are implemented today: the OpenAI wire
format, which covers OpenAI itself and any server implementing it, and Ollama. The in-process
`piramid` provider slot waits for the custom decoder backend. LRU-cached and retried.

This crate depends on nothing in `piramid-database`, which is what keeps a collection searchable
with no model loaded. A hook implementation that searches a collection during generation is a
separate crate depending on both this one and `piramid-database`.

Part of [Piramid](https://github.com/ashworks1706/piramid). See
[`docs/ARCHITECTURE.md`](../../../docs/ARCHITECTURE.md) for how the crates fit together.
