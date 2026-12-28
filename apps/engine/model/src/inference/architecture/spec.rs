//! What a model looks like: its family, its precision and its sizes.

use piramid_core::error::InferenceError;

use crate::inference::kv_cache::KvLayout;

/// The decoder families this build can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Architecture {
    /// Qwen2 and Qwen2.5: biased query, key and value projections.
    Qwen2,
    /// Qwen3 dense: unbiased projections and per-head query and key normalisation.
    Qwen3,
}

impl Architecture {
    /// The model_type string a checkpoint names this architecture by.
    pub fn as_str(&self) -> &'static str {
        match self {
            Architecture::Qwen2 => "qwen2",
            Architecture::Qwen3 => "qwen3",
        }
    }

    /// Parse a model_type string.
    pub fn parse(name: &str) -> Result<Self, InferenceError> {
        match name {
            "qwen2" => Ok(Architecture::Qwen2),
            "qwen3" => Ok(Architecture::Qwen3),
            other => Err(InferenceError::Load(format!(
                "architecture {other} is not supported; expected qwen2 or qwen3"
            ))),
        }
    }
}

/// Precision a checkpoint or cache holds its floats at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// 32-bit float.
    F32,
    /// 16-bit float.
    F16,
    /// 16-bit brain float.
    Bf16,
}

impl Precision {
    /// Bytes per element.
    pub fn bytes(&self) -> usize {
        match self {
            Precision::F32 => 4,
            Precision::F16 | Precision::Bf16 => 2,
        }
    }

    /// Parse the torch_dtype string of a config.json.
    pub(super) fn from_torch_dtype(name: &str) -> Result<Self, InferenceError> {
        match name {
            "float32" => Ok(Precision::F32),
            "float16" => Ok(Precision::F16),
            "bfloat16" => Ok(Precision::Bf16),
            other => Err(InferenceError::Load(format!(
                "checkpoint torch_dtype {other} is not supported"
            ))),
        }
    }
}

// the weights file is just a big pile of numbers. this tells us how to read it: how many layers,
// how wide, how many heads. everything comes from config.json, so a 0.5B and a 7B model run with
// the same code.
/// What a checkpoint declares about its shape, read from config.json.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelSpec {
    /// Decoder family.
    pub architecture: Architecture,
    /// Vocabulary entries in the embedding and output projection.
    pub vocab_size: usize,
    /// Width of the residual stream.
    pub hidden_size: usize,
    /// Width of the feed-forward inner layer.
    pub intermediate_size: usize,
    /// Decoder layers.
    pub layers: usize,
    /// Query heads.
    pub attention_heads: usize,
    // often fewer than the query heads, like 14 queries and 2 kv heads. then 7 queries share one
    // pair. thats called grouped query attention, and it makes the kv cache 7 times smaller.
    /// Key and value heads.
    pub kv_heads: usize,
    /// Width of one attention head.
    pub head_dim: usize,
    /// Whether the query, key and value projections carry a bias.
    pub qkv_bias: bool,
    /// Whether queries and keys are RMS-normalised per head before rotation.
    pub qk_norm: bool,
    /// Rotary embedding base.
    pub rope_theta: f64,
    /// RMS normalisation epsilon.
    pub rms_norm_eps: f64,
    /// Longest position the checkpoint was trained for.
    pub max_position_embeddings: usize,
    /// Whether the output projection reuses the embedding matrix.
    pub tie_word_embeddings: bool,
    /// Precision the weights are stored at.
    pub stored_precision: Precision,
    /// Token ids that end a generation, from config.json and generation_config.json.
    pub eos_token_ids: Vec<u32>,
}

impl ModelSpec {
    // we only want to know: does it fit on the gpu? so count the numbers before loading anything.
    /// Weight elements the checkpoint holds, counting a tied output projection once.
    pub fn parameter_count(&self) -> u64 {
        let hidden = self.hidden_size as u64;
        let head_dim = self.head_dim as u64;
        let query_width = self.attention_heads as u64 * head_dim;
        let kv_width = self.kv_heads as u64 * head_dim;

        // query and output, then key and value.
        let projections = 2 * hidden * query_width + 2 * hidden * kv_width;
        let bias = if self.qkv_bias {
            query_width + 2 * kv_width
        } else {
            0
        };
        let qk_norm = if self.qk_norm { 2 * head_dim } else { 0 };
        let attention = projections + bias + qk_norm;
        // gate, up and down.
        let mlp = 3 * hidden * self.intermediate_size as u64;
        let norms = 2 * hidden;
        let layer = attention + mlp + norms;

        let embedding = self.vocab_size as u64 * hidden;
        let output = if self.tie_word_embeddings {
            0
        } else {
            embedding
        };
        let final_norm = hidden;
        embedding + self.layers as u64 * layer + final_norm + output
    }

    /// Cache shape for this model at a given element precision.
    pub fn kv_layout(&self, precision: Precision) -> KvLayout {
        KvLayout {
            layers: self.layers,
            kv_heads: self.kv_heads,
            head_dim: self.head_dim,
            bytes_per_element: precision.bytes(),
        }
    }
}
