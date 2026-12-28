//! Reading a [ModelSpec] from the json files of a checkpoint directory.

use std::path::Path;

use piramid_core::error::InferenceError;
use serde::Deserialize;

use super::{Architecture, ModelSpec, Precision};

/// Rotary embedding base of a config.json that names none.
const DEFAULT_ROPE_THETA: f64 = 10_000.0;

/// The fields of config.json we read.
#[derive(Debug, Deserialize)]
struct RawConfig {
    model_type: String,
    vocab_size: usize,
    hidden_size: usize,
    intermediate_size: usize,
    num_hidden_layers: usize,
    num_attention_heads: usize,
    num_key_value_heads: Option<usize>,
    head_dim: Option<usize>,
    attention_bias: Option<bool>,
    rope_theta: Option<f64>,
    rms_norm_eps: f64,
    max_position_embeddings: usize,
    #[serde(default)]
    tie_word_embeddings: bool,
    hidden_act: Option<String>,
    #[serde(default)]
    use_sliding_window: bool,
    torch_dtype: Option<String>,
    eos_token_id: Option<TokenIds>,
    rope_scaling: Option<serde_json::Value>,
}

/// The fields of generation_config.json we read.
#[derive(Debug, Deserialize)]
struct RawGenerationConfig {
    eos_token_id: Option<TokenIds>,
}

/// One id or a list of them, checkpoints write both.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TokenIds {
    One(u32),
    Many(Vec<u32>),
}

impl TokenIds {
    fn into_vec(self) -> Vec<u32> {
        match self {
            TokenIds::One(id) => vec![id],
            TokenIds::Many(ids) => ids,
        }
    }
}

impl RawConfig {
    // these switches change the math. if we just ignored them the model would still talk, only a
    // bit wrong, and thats the hardest bug to find. so refuse to load.
    /// Refuse a checkpoint that needs something this build does not do.
    fn ensure_supported(&self) -> Result<(), InferenceError> {
        if self.use_sliding_window {
            return Err(config_error("use_sliding_window is not supported"));
        }
        let scales_rope = self
            .rope_scaling
            .as_ref()
            .is_some_and(|value| !value.is_null());
        if scales_rope {
            return Err(config_error("rope_scaling is not supported"));
        }
        match self.hidden_act.as_deref() {
            None | Some("silu") => Ok(()),
            Some(other) => Err(config_error(format!(
                "hidden_act {other} is not supported; expected silu"
            ))),
        }
    }

    /// Key and value heads: the declared number, which must divide the query heads evenly.
    fn kv_heads(&self) -> Result<usize, InferenceError> {
        if self.num_attention_heads == 0 {
            return Err(config_error("num_attention_heads is zero"));
        }
        let kv_heads = self.num_key_value_heads.unwrap_or(self.num_attention_heads);
        if kv_heads == 0 || !self.num_attention_heads.is_multiple_of(kv_heads) {
            return Err(config_error(format!(
                "{} attention heads are not a multiple of {kv_heads} key/value heads",
                self.num_attention_heads
            )));
        }
        Ok(kv_heads)
    }
}

impl ModelSpec {
    /// Read config.json, and generation_config.json when present, from a checkpoint directory.
    pub fn from_dir(dir: &Path) -> Result<Self, InferenceError> {
        let config_path = dir.join("config.json");
        let config = std::fs::read_to_string(&config_path)
            .map_err(|error| InferenceError::Load(format!("{}: {error}", config_path.display())))?;
        let generation = match std::fs::read_to_string(dir.join("generation_config.json")) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(InferenceError::Load(format!(
                    "generation_config.json: {error}"
                )))
            }
        };
        Self::from_json(&config, generation.as_deref())
    }

    /// Parse the text of config.json and, optionally, generation_config.json.
    pub fn from_json(config: &str, generation: Option<&str>) -> Result<Self, InferenceError> {
        let raw: RawConfig =
            serde_json::from_str(config).map_err(|error| config_error(error.to_string()))?;
        let architecture = Architecture::parse(&raw.model_type)?;
        raw.ensure_supported()?;
        let kv_heads = raw.kv_heads()?;
        let head_dim = raw
            .head_dim
            .unwrap_or(raw.hidden_size / raw.num_attention_heads);
        let (qkv_bias, qk_norm) = match architecture {
            Architecture::Qwen2 => (true, false),
            Architecture::Qwen3 => (raw.attention_bias.unwrap_or(false), true),
        };
        let eos_token_ids = eos_token_ids(raw.eos_token_id, generation)?;
        Ok(Self {
            architecture,
            vocab_size: raw.vocab_size,
            hidden_size: raw.hidden_size,
            intermediate_size: raw.intermediate_size,
            layers: raw.num_hidden_layers,
            attention_heads: raw.num_attention_heads,
            kv_heads,
            head_dim,
            qkv_bias,
            qk_norm,
            rope_theta: raw.rope_theta.unwrap_or(DEFAULT_ROPE_THETA),
            rms_norm_eps: raw.rms_norm_eps,
            max_position_embeddings: raw.max_position_embeddings,
            tie_word_embeddings: raw.tie_word_embeddings,
            stored_precision: match raw.torch_dtype.as_deref() {
                Some(name) => Precision::from_torch_dtype(name)?,
                None => Precision::F32,
            },
            eos_token_ids,
        })
    }
}

// eos = "im done". some checkpoints have more than one, and they are written in two different
// files. miss one and the model never stops.
/// The end-of-sequence ids of config.json joined with those of generation_config.json.
fn eos_token_ids(
    config: Option<TokenIds>,
    generation: Option<&str>,
) -> Result<Vec<u32>, InferenceError> {
    let mut ids = config.map(TokenIds::into_vec).unwrap_or_default();
    let Some(text) = generation else {
        return Ok(ids);
    };
    let generation: RawGenerationConfig = serde_json::from_str(text)
        .map_err(|error| InferenceError::Load(format!("generation_config.json: {error}")))?;
    let more_ids = generation.eos_token_id.map(TokenIds::into_vec);
    for id in more_ids.unwrap_or_default() {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The error for a config.json we cannot load, with the reason.
fn config_error(reason: impl std::fmt::Display) -> InferenceError {
    InferenceError::Load(format!("config.json: {reason}"))
}
