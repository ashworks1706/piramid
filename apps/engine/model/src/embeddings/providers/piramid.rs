//! The in-process provider: a Qwen3 embedding checkpoint run on this process's model runtime.

// a generation model and an embedding model are almost the same thing. both read the text layer
// by layer. only the end is different: one guesses the next word, the other says "ok, here is
// what i understood", and thats the vector. so we can use the same runtime.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use piramid_core::config::{Dtype, EmbeddingConfig};
use piramid_core::error::embedding::EmbeddingError;
use piramid_core::error::InferenceError;

use crate::embeddings::embedder::{Embedder, EmbeddingResponse, EmbeddingResult};
use crate::inference::architecture::{DecoderModel, ModelSpec, StepBatch, StepSequence};
use crate::inference::backends::candle::loader::load_decoder;
use crate::inference::backends::candle::QwenModel;
use crate::inference::backends::tokenizers::JsonTokenizer;
use crate::inference::tokenizer::Tokenizer;

/// Embeds text with a checkpoint loaded into this process.
pub struct PiramidEmbedder {
    model: Arc<Mutex<QwenModel>>,
    tokenizer: Arc<dyn Tokenizer>,
    name: String,
    max_tokens: usize,
}

impl std::fmt::Debug for PiramidEmbedder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PiramidEmbedder")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl PiramidEmbedder {
    /// Load the checkpoint directory named by config.model.
    pub fn new(config: &EmbeddingConfig) -> EmbeddingResult<Self> {
        let options = config
            .piramid_options()
            .map_err(EmbeddingError::ConfigError)?;
        let dir = PathBuf::from(&config.model);
        let load = |dir: &Path| -> Result<Self, InferenceError> {
            let spec = ModelSpec::from_dir(dir)?;
            let loaded = load_decoder(dir, spec, &options.device, options.dtype, Dtype::Auto)?;
            let mut model = loaded.model;
            model.allocate_cache(options.max_tokens)?;
            Ok(Self {
                model: Arc::new(Mutex::new(model)),
                tokenizer: Arc::new(JsonTokenizer::load(dir)?),
                name: config.model.clone(),
                max_tokens: options.max_tokens,
            })
        };
        load(&dir).map_err(|error| {
            EmbeddingError::ConfigError(format!("startup.embedding.model: {error}"))
        })
    }
}

// we take the hidden state of the last token. its the only one that has seen the whole text,
// because every token can only look back.
/// Run one text through the model and return its pooled, normalised embedding.
pub fn embed_tokens(model: &mut QwenModel, tokens: Vec<u32>) -> Result<Vec<f32>, InferenceError> {
    let count = u32::try_from(tokens.len()).map_err(|_| {
        InferenceError::InvalidRequest(format!("{} tokens exceed u32::MAX", tokens.len()))
    })?;
    let batch = StepBatch {
        sequences: vec![StepSequence {
            tokens,
            start: 0,
            write_slots: (0..count).collect(),
            context_slots: (0..count).collect(),
            logits: true,
        }],
    };
    let mut pass = model.begin(&batch)?;
    for layer in 0..model.spec().layers {
        model.layer(&mut pass, layer)?;
    }
    let mut vector = model
        .pool(pass)?
        .pop()
        .ok_or_else(|| InferenceError::Runtime("the pass pooled no sequence".to_string()))?;
    normalize(&mut vector)?;
    Ok(vector)
}

/// Scale a vector to unit length. Errors when its norm is zero or not finite.
pub fn normalize(vector: &mut [f32]) -> Result<(), InferenceError> {
    let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !(norm.is_finite() && norm > 0.0) {
        return Err(InferenceError::Runtime(format!(
            "the pooled hidden state has norm {norm}"
        )));
    }
    for value in vector {
        *value /= norm;
    }
    Ok(())
}

/// The token count of a text, refusing one with no tokens or more than max_tokens.
pub fn token_count(tokens: usize, max_tokens: usize) -> EmbeddingResult<u32> {
    if tokens == 0 {
        return Err(EmbeddingError::InvalidInput(
            "the text has no tokens".to_string(),
        ));
    }
    if tokens > max_tokens {
        return Err(EmbeddingError::InvalidInput(format!(
            "the text has {tokens} tokens, more than max_tokens {max_tokens}"
        )));
    }
    u32::try_from(tokens)
        .map_err(|_| EmbeddingError::InvalidInput(format!("{tokens} tokens exceed u32::MAX")))
}

/// Maps a model failure to an embedding error: a refusal is invalid input, else a bad response.
pub fn model_error(error: InferenceError) -> EmbeddingError {
    match error {
        InferenceError::InvalidRequest(message) => EmbeddingError::InvalidInput(message),
        other => EmbeddingError::InvalidResponse(other.to_string()),
    }
}

#[async_trait]
impl Embedder for PiramidEmbedder {
    async fn embed(&self, text: &str) -> EmbeddingResult<EmbeddingResponse> {
        let tokens = self
            .tokenizer
            .encode_with_template(text)
            .map_err(|error| EmbeddingError::InvalidInput(error.to_string()))?;
        let count = token_count(tokens.len(), self.max_tokens)?;
        let model = Arc::clone(&self.model);
        let embedding =
            // this is heavy math and not waiting. on a normal async thread it would block all the
            // other requests, so it goes to an extra thread.
            tokio::task::spawn_blocking(move || embed_tokens(&mut model.lock(), tokens))
                .await
                .map_err(|error| EmbeddingError::ProviderUnavailable(error.to_string()))?
                .map_err(model_error)?;
        Ok(EmbeddingResponse {
            embedding,
            tokens: Some(count),
            model: self.name.clone(),
        })
    }

    fn provider_name(&self) -> &'static str {
        "piramid"
    }

    fn model_name(&self) -> &str {
        &self.name
    }
}
