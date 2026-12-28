//! Model execution: the forward pass, its memory, and how retrieval enters it.

use serde::{Deserialize, Serialize};

use super::HardwareConfig;

/// Model execution and everything under it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct InferenceConfig {
    /// Load a model at startup and serve the generation endpoints.
    pub enabled: bool,

    /// Directory or file holding the weights.
    pub model_path: Option<String>,

    /// Name clients address the model by, the OpenAI model id. None uses the model_path name.
    pub model_name: Option<String>,

    /// Directory holding tokenizer.json and tokenizer_config.json, if not the checkpoint directory.
    pub tokenizer_path: Option<String>,

    /// Which forked model file drives the pass. None reads it from the checkpoint.
    pub architecture: Option<String>,

    /// Device to load onto: cpu or cuda:N. None picks cuda under the gpu profile, else cpu.
    pub device: Option<String>,

    /// Precision weights are held at. Auto is checkpoint precision on a GPU, fp32 on the cpu.
    pub dtype: Dtype,

    /// Longest prompt plus completion, in tokens.
    pub max_sequence_length: usize,

    /// Run a throwaway pass at boot.
    pub warmup: bool,

    /// How requests become forward passes.
    pub batching: BatchingConfig,
    /// Paged key/value cache for attention.
    pub kv_cache: KvCacheConfig,
    /// How the next token is drawn from the logits.
    pub sampling: SamplingConfig,
    /// Retrieval fused into the forward pass.
    pub fusion: FusionConfig,
    /// Precomputed key/value states for retrieved documents.
    pub document_kv: DocumentKvConfig,
}

impl Default for InferenceConfig {
    fn default() -> Self {
        InferenceConfig {
            enabled: false,
            model_path: None,
            model_name: None,
            tokenizer_path: None,
            architecture: None,
            device: None,
            dtype: Dtype::Auto,
            max_sequence_length: 4096,
            warmup: true,
            batching: BatchingConfig::default(),
            kv_cache: KvCacheConfig::default(),
            sampling: SamplingConfig::default(),
            fusion: FusionConfig::default(),
            document_kv: DocumentKvConfig::default(),
        }
    }
}

/// Numeric precision of weights or cached keys and values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Dtype {
    /// Chosen by the setting that holds it.
    #[default]
    Auto,
    /// 32-bit float.
    Fp32,
    /// 16-bit float.
    Fp16,
    /// 16-bit brain float.
    Bf16,
}

// batching = the gpu is a bus. driving with one person costs almost the same as with eight, so
// fill the seats.
//
// continuous: people can get on at every stop, not only when the bus is empty again.
// chunked_prefill: somebody with 100 suitcases (a very long prompt) loads them a few at a time,
// so the others dont have to wait.
/// How requests become forward passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BatchingConfig {
    /// Sequences in one forward pass.
    pub max_batch_size: usize,

    /// Sequences admitted and waiting, across all passes. max_batch_size bounds one step.
    pub max_queue_depth: usize,

    /// Token ceiling per step.
    pub max_batched_tokens: usize,

    /// Admit new requests into a running batch between steps.
    pub continuous: bool,

    /// Split a long prefill across steps.
    pub chunked_prefill: bool,

    /// Tokens per prefill chunk when chunked_prefill is on.
    pub prefill_chunk_tokens: usize,

    /// How long a request may wait for a slot before it is refused. None waits forever.
    pub queue_timeout_ms: Option<u64>,
}

impl Default for BatchingConfig {
    fn default() -> Self {
        BatchingConfig {
            max_batch_size: 8,
            max_queue_depth: 256,
            max_batched_tokens: 8192,
            continuous: false,
            chunked_prefill: false,
            prefill_chunk_tokens: 2048,
            queue_timeout_ms: Some(30_000),
        }
    }
}

// the kv cache: for every new token the model looks back at all the old ones. it would have to
// calculate the keys and values of them again every time, so we keep them. more memory, much less
// work.
//
// pages of 16 tokens, because we never know how long an answer gets. so give out small pieces
// when they are needed, and not one huge block at the start.
/// Paged key/value cache for attention.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct KvCacheConfig {
    /// Total budget across every live sequence. Required on the cpu; caps device_fraction on a GPU.
    pub max_bytes: Option<u64>,

    /// Tokens per page. Pages are the unit of allocation and eviction.
    pub page_size: usize,

    /// Precision the cache is held at. Auto is the precision of the weights.
    pub dtype: Dtype,

    /// Fraction of device memory left after weights that the cache may claim.
    pub device_fraction: f32,

    /// Share pages between sequences with an identical prefix, such as a common system prompt.
    pub prefix_sharing: bool,

    /// What happens to a running sequence that loses its pages.
    pub preemption: Preemption,
}

impl Default for KvCacheConfig {
    fn default() -> Self {
        KvCacheConfig {
            max_bytes: None,
            page_size: 16,
            dtype: Dtype::Auto,
            device_fraction: 0.9,
            prefix_sharing: true,
            preemption: Preemption::Recompute,
        }
    }
}

/// What a preempted sequence does with its pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Preemption {
    /// Drop them and recompute from the prompt when the sequence resumes.
    #[default]
    Recompute,
    /// Copy them to host memory and back. Not implemented.
    Swap,
}

// the model gives a score for every word it knows, and here we decide how to pick:
// temperature 0 -> always the best one, same answer every time
// higher -> more random
// top_k -> only from the best k
// top_p -> only from the best ones that together make p percent
/// How the next token is drawn from the logits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SamplingConfig {
    /// Draw temperature. 0.0 is greedy.
    pub temperature: f32,

    /// Nucleus cutoff. None disables it.
    pub top_p: Option<f32>,

    /// Keep only this many highest-probability tokens. None disables it.
    pub top_k: Option<usize>,

    /// Penalty on tokens already produced. 1.0 is no penalty.
    pub repetition_penalty: f32,

    /// How far back the repetition penalty looks.
    pub repetition_window: usize,

    /// Default completion length when a request does not say.
    pub max_new_tokens: usize,

    /// Strings that end a generation.
    pub stop: Vec<String>,

    /// Fixed seed for the sampler. None is nondeterministic.
    pub seed: Option<u64>,
}

impl Default for SamplingConfig {
    fn default() -> Self {
        SamplingConfig {
            temperature: 0.0,
            top_p: None,
            top_k: None,
            repetition_penalty: 1.0,
            repetition_window: 64,
            max_new_tokens: 512,
            stop: Vec::new(),
            seed: None,
        }
    }
}

// the big idea of the project, and its not built yet. today: search first, put the text in the
// prompt, generate. the idea here: search while the model is thinking. the settings are already
// here so the shape is clear, but validate refuses all of them except chunk_tokens.
/// Retrieval fused into the forward pass, through piramid_model::fusion::RetrievalHook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FusionConfig {
    /// Call the retrieval hook during generation.
    pub enabled: bool,

    /// Which hook implementation to install, by registered name.
    pub hook: Option<String>,

    /// Which collection the hook queries. None uses the one named by the request.
    pub collection: Option<String>,

    /// Where in the pass retrieval may fire.
    pub point: RetrievalPointKind,

    /// Neighbours fetched per hook call.
    pub top_k: usize,

    /// Candidates fetched before filtering, as a multiple of top_k.
    pub overfetch: usize,

    /// Drop neighbours scoring below this. None keeps every hit search returns.
    pub score_threshold: Option<f32>,

    /// Tokens between calls when point is chunk-boundary.
    pub chunk_tokens: usize,

    /// Fire every Nth decoder layer when point is layer-entry.
    pub layer_stride: usize,

    /// Hard ceiling on hook calls per generated sequence. None is unlimited.
    pub max_calls_per_sequence: Option<usize>,

    /// Abandon a retrieval that has not returned within this budget. None always waits.
    pub deadline_us: Option<u64>,

    /// What a missed deadline does.
    pub on_deadline_miss: DeadlineMiss,

    /// Run retrieval on its own device stream.
    pub own_stream: bool,

    /// Suppress a document already fused earlier in the same sequence.
    pub dedupe_across_calls: bool,

    /// Tokens the prompt-stuffed control arm may spend.
    pub token_budget: Option<usize>,

    /// Store token ids for retrieved documents.
    pub pretokenize_documents: bool,

    /// Trained adapter weights, for architectures that have not been forked.
    pub adapter_path: Option<String>,
}

impl Default for FusionConfig {
    fn default() -> Self {
        FusionConfig {
            enabled: false,
            hook: None,
            collection: None,
            point: RetrievalPointKind::SequenceStart,
            top_k: 8,
            overfetch: 1,
            score_threshold: None,
            chunk_tokens: 32,
            layer_stride: 1,
            max_calls_per_sequence: None,
            deadline_us: Some(100),
            on_deadline_miss: DeadlineMiss::Skip,
            own_stream: true,
            dedupe_across_calls: true,
            token_budget: None,
            pretokenize_documents: true,
            adapter_path: None,
        }
    }
}

/// Where in the forward pass a hook may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RetrievalPointKind {
    /// Once, before the first token.
    #[default]
    SequenceStart,
    /// Every chunk_tokens generated tokens.
    ChunkBoundary,
    /// Between decoder layers, every layer_stride of them.
    LayerEntry,
}

/// What happens when retrieval misses its deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DeadlineMiss {
    /// Continue the pass without the neighbours.
    #[default]
    Skip,
    /// Block until retrieval returns.
    Stall,
    /// Fail the request.
    Error,
}

// also not built yet. the idea: if the same document is retrieved again and again, why read it
// from zero every time? keep its keys and values and just put them in.
/// Precomputed key/value states for retrieved documents, reused at prefill.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DocumentKvConfig {
    /// Store and reuse document states at prefill.
    pub enabled: bool,

    /// Budget for the store, drawn from the same device memory as the live KV cache.
    pub max_bytes: Option<u64>,

    /// Where the states are held.
    pub storage: DocumentKvStorage,

    /// Fraction of a reused document's tokens recomputed to repair context dependence.
    pub recompute_ratio: f32,
}

impl Default for DocumentKvConfig {
    fn default() -> Self {
        DocumentKvConfig {
            enabled: false,
            max_bytes: None,
            storage: DocumentKvStorage::Host,
            recompute_ratio: 0.15,
        }
    }
}

/// Where precomputed document states live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DocumentKvStorage {
    /// Device memory.
    Device,
    /// Host memory.
    #[default]
    Host,
    /// A sidecar beside the collection.
    Disk,
}

impl InferenceConfig {
    /// The device the model loads onto: device when set, else cuda under the gpu profile, else cpu.
    pub fn resolved_device(&self, hardware: &HardwareConfig) -> String {
        match &self.device {
            Some(device) => device.clone(),
            None if hardware.gpu_enabled() => format!("cuda:{}", hardware.gpu.device_ordinal),
            None => "cpu".to_string(),
        }
    }

    /// Reject anything the build cannot honour.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_model()?;
        self.validate_unbuilt_features()?;
        self.batching.validate()?;
        self.kv_cache.validate()?;
        self.sampling
            .validate()
            .map_err(|error| format!("runtime.inference.sampling: {error}"))
    }

    /// Check the settings that name the model and where it runs.
    fn validate_model(&self) -> Result<(), String> {
        if self.enabled && self.model_path.is_none() {
            return Err("runtime.inference.model_path: required when inference is enabled".into());
        }
        if self.model_name.as_deref().is_some_and(str::is_empty) {
            return Err("runtime.inference.model_name: must not be empty".into());
        }
        if let Some(device) = &self.device {
            DeviceSelection::parse(device)
                .map_err(|error| format!("runtime.inference.device: {error}"))?;
        }
        if let Some(name) = &self.architecture {
            if name != "qwen2" && name != "qwen3" {
                return Err(format!(
                    "runtime.inference.architecture: {name} is not qwen2 or qwen3"
                ));
            }
        }
        if self.max_sequence_length == 0 {
            return Err("runtime.inference.max_sequence_length: must be >= 1".into());
        }
        Ok(())
    }

    /// Refuse a setting that is planned but that nothing reads yet.
    fn validate_unbuilt_features(&self) -> Result<(), String> {
        let fusion_defaults = FusionConfig {
            chunk_tokens: self.fusion.chunk_tokens,
            ..FusionConfig::default()
        };
        if self.fusion != fusion_defaults {
            return Err(
                "runtime.inference.fusion: not implemented yet (roadmap v0.6.0), so every key \
                 except chunk_tokens must stay at its default"
                    .into(),
            );
        }
        if self.fusion.chunk_tokens == 0 {
            return Err("runtime.inference.fusion.chunk_tokens: must be >= 1".into());
        }
        if self.document_kv != DocumentKvConfig::default() {
            return Err(
                "runtime.inference.document_kv: not implemented yet (roadmap v0.6.0), so every \
                 key must stay at its default"
                    .into(),
            );
        }
        Ok(())
    }
}

impl BatchingConfig {
    /// Reject limits that would leave the scheduler nothing to plan with.
    pub fn validate(&self) -> Result<(), String> {
        if self.max_batch_size == 0 {
            return Err("runtime.inference.batching.max_batch_size: must be >= 1".into());
        }
        if self.max_queue_depth < self.max_batch_size {
            return Err(
                "runtime.inference.batching.max_queue_depth: must be >= max_batch_size".into(),
            );
        }
        if self.max_batched_tokens == 0 {
            return Err("runtime.inference.batching.max_batched_tokens: must be >= 1".into());
        }
        if self.prefill_chunk_tokens == 0 {
            return Err("runtime.inference.batching.prefill_chunk_tokens: must be >= 1".into());
        }
        Ok(())
    }
}

impl KvCacheConfig {
    /// Reject a cache with no room in it, and a preemption that is not built yet.
    pub fn validate(&self) -> Result<(), String> {
        if self.preemption == Preemption::Swap {
            return Err(
                "runtime.inference.kv_cache.preemption: swap is not implemented yet; use recompute"
                    .into(),
            );
        }
        if self.page_size == 0 {
            return Err("runtime.inference.kv_cache.page_size: must be >= 1".into());
        }
        if !(0.0..=1.0).contains(&self.device_fraction) {
            return Err(
                "runtime.inference.kv_cache.device_fraction: must be within 0.0..=1.0".into(),
            );
        }
        Ok(())
    }
}

/// The device a model loads onto, parsed from a device setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSelection {
    /// The host processor.
    Cpu,
    /// A CUDA device by ordinal.
    Cuda(usize),
}

impl DeviceSelection {
    /// Parse cpu or cuda:N, erroring on any other name.
    pub fn parse(name: &str) -> Result<Self, String> {
        if name == "cpu" {
            return Ok(Self::Cpu);
        }
        name.strip_prefix("cuda:")
            .and_then(|ordinal| ordinal.parse().ok())
            .map(Self::Cuda)
            .ok_or_else(|| format!("{name} is not cpu or cuda:N"))
    }
}

impl SamplingConfig {
    /// Check sampling settings, naming the field that is out of range.
    pub fn validate(&self) -> Result<(), String> {
        if !(self.temperature >= 0.0 && self.temperature.is_finite()) {
            return Err(format!(
                "temperature must be >= 0, got {}",
                self.temperature
            ));
        }
        if let Some(top_p) = self.top_p {
            if !(top_p > 0.0 && top_p <= 1.0) {
                return Err(format!("top_p must be within (0, 1], got {top_p}"));
            }
        }
        if self.top_k == Some(0) {
            return Err("top_k must be >= 1".into());
        }
        if !(self.repetition_penalty > 0.0 && self.repetition_penalty.is_finite()) {
            return Err(format!(
                "repetition_penalty must be > 0, got {}",
                self.repetition_penalty
            ));
        }
        if self.max_new_tokens == 0 {
            return Err("max_new_tokens must be >= 1".into());
        }
        if self.stop.iter().any(String::is_empty) {
            return Err("stop strings must not be empty".into());
        }
        // temperature 0 always takes the best token, so top_k, top_p and seed would do nothing.
        // if you set them you probably think they do something, so tell you.
        if self.temperature == 0.0 {
            for (field, set) in [
                ("top_p", self.top_p.is_some()),
                ("top_k", self.top_k.is_some()),
                ("seed", self.seed.is_some()),
            ] {
                if set {
                    return Err(format!(
                        "{field} requires temperature > 0; temperature 0 is greedy"
                    ));
                }
            }
        }
        Ok(())
    }
}
