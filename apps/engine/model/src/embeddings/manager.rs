//! The embeddings domain entry.

use std::sync::Arc;

use piramid_core::config::EmbeddingConfig;
use piramid_core::stats::EmbedMetrics;

use crate::embeddings::embedder::{Embedder, EmbeddingResult};
use crate::embeddings::providers::create_embedder;
use crate::embeddings::retry::RetryEmbedder;

/// Owns the embedding stack and its throughput counters.
pub struct EmbeddingsManager {
    embedder: Option<Arc<dyn Embedder>>,
    metrics: EmbedMetrics,
}

impl EmbeddingsManager {
    /// A manager with no provider configured; every embed request reports unavailable.
    pub fn disabled() -> Self {
        Self {
            embedder: None,
            metrics: EmbedMetrics::default(),
        }
    }

    /// Wraps a caller-built embedder, such as a provider this crate cannot construct, in retries.
    pub fn with_embedder(embedder: Arc<dyn Embedder>) -> Self {
        Self {
            embedder: Some(Arc::new(RetryEmbedder::new(embedder))),
            metrics: EmbedMetrics::default(),
        }
    }

    // like an onion: retry on the outside, then the cache, the real provider in the middle.
    // nobody inside knows about the layers around it.
    /// Build the full stack config names: provider, response cache, retries.
    pub fn from_config(config: &EmbeddingConfig) -> EmbeddingResult<Self> {
        let embedder = create_embedder(config)?;
        Ok(Self {
            embedder: Some(Arc::new(RetryEmbedder::new(embedder))),
            metrics: EmbedMetrics::default(),
        })
    }

    /// Whether a provider is configured.
    pub fn is_configured(&self) -> bool {
        self.embedder.is_some()
    }

    /// The configured embedder, if any.
    pub fn embedder(&self) -> Option<&Arc<dyn Embedder>> {
        self.embedder.as_ref()
    }

    /// Throughput counters for the embedding path.
    pub fn metrics(&self) -> &EmbedMetrics {
        &self.metrics
    }
}
