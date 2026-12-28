//! Provider selection: turn an EmbeddingConfig into an Embedder.

use std::num::NonZeroUsize;
use std::sync::Arc;

use piramid_core::config::{EmbeddingConfig, EmbeddingProvider};
use piramid_core::error::embedding::EmbeddingError;

use super::ollama::OllamaEmbedder;
use super::openai::OpenAIEmbedder;
use crate::embeddings::cache::CachedEmbedder;
use crate::embeddings::embedder::{Embedder, EmbeddingResult};

/// Build the embedder named by config, wrapped in the response cache when the config enables it.
pub fn create_embedder(config: &EmbeddingConfig) -> EmbeddingResult<Arc<dyn Embedder>> {
    let capacity = cache_capacity(config)?;
    match config.provider {
        EmbeddingProvider::OpenAI => Ok(with_cache(OpenAIEmbedder::new(config)?, capacity)),
        EmbeddingProvider::Ollama => Ok(with_cache(OllamaEmbedder::new(config)?, capacity)),
        EmbeddingProvider::Piramid => piramid_embedder(config, capacity),
    }
}

/// How many texts the cache holds. None when it is switched off.
fn cache_capacity(config: &EmbeddingConfig) -> EmbeddingResult<Option<NonZeroUsize>> {
    if !config.cache.enabled {
        return Ok(None);
    }
    match NonZeroUsize::new(config.cache.entries) {
        Some(capacity) => Ok(Some(capacity)),
        None => Err(EmbeddingError::ConfigError(
            "startup.embedding.cache.entries: must be >= 1, or set enabled: false".to_string(),
        )),
    }
}

/// The embedder itself, or with a cache around it when there is a capacity.
fn with_cache<E: Embedder + 'static>(
    embedder: E,
    capacity: Option<NonZeroUsize>,
) -> Arc<dyn Embedder> {
    match capacity {
        Some(capacity) => Arc::new(CachedEmbedder::new(embedder, capacity)),
        None => Arc::new(embedder),
    }
}

#[cfg(feature = "inference-candle")]
fn piramid_embedder(
    config: &EmbeddingConfig,
    capacity: Option<NonZeroUsize>,
) -> EmbeddingResult<Arc<dyn Embedder>> {
    let embedder = super::piramid::PiramidEmbedder::new(config)?;
    Ok(with_cache(embedder, capacity))
}

#[cfg(not(feature = "inference-candle"))]
fn piramid_embedder(
    _config: &EmbeddingConfig,
    _capacity: Option<NonZeroUsize>,
) -> EmbeddingResult<Arc<dyn Embedder>> {
    Err(EmbeddingError::ConfigError(
        "startup.embedding.provider: piramid needs a build with the inference-candle feature"
            .to_string(),
    ))
}
