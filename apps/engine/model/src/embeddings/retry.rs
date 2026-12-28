//! Retry wrapper for embedding providers, with exponential backoff on recoverable errors.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::time::sleep;

use crate::embeddings::{Embedder, EmbeddingResponse, EmbeddingResult};

// wait 1 second, then 2, then 4. why longer every time? if the server is drowning, asking again
// immediately makes it worse.
/// An [Embedder] that retries recoverable failures with doubling delays.
pub struct RetryEmbedder {
    inner: Arc<dyn Embedder>,
    config: RetryConfig,
}

/// Retry count and backoff bounds for a [RetryEmbedder].
#[derive(Clone, Debug)]
pub struct RetryConfig {
    /// Attempts after the first before the error is returned.
    pub max_retries: u32,
    /// Delay before the first retry, in milliseconds.
    pub initial_delay_ms: u64,
    /// Ceiling the doubling delay stops at, in milliseconds.
    pub max_delay_ms: u64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            initial_delay_ms: 1000,
            max_delay_ms: 30000,
        }
    }
}

impl RetryEmbedder {
    /// Wrap embedder with the default retry settings.
    pub fn new(embedder: Arc<dyn Embedder>) -> Self {
        Self::with_config(embedder, RetryConfig::default())
    }

    /// Wrap embedder with the given retry settings.
    pub fn with_config(embedder: Arc<dyn Embedder>, config: RetryConfig) -> Self {
        Self {
            inner: embedder,
            config,
        }
    }
}

#[async_trait]
impl Embedder for RetryEmbedder {
    async fn embed(&self, text: &str) -> EmbeddingResult<EmbeddingResponse> {
        let mut attempt = 0;
        let mut delay_ms = self.config.initial_delay_ms;
        loop {
            let error = match self.inner.embed(text).await {
                Ok(response) => return Ok(response),
                Err(error) => error,
            };
            attempt += 1;
            if !error.is_recoverable() || attempt > self.config.max_retries {
                return Err(error);
            }

            tracing::warn!(
                attempt,
                max_retries = self.config.max_retries,
                delay_ms,
                error = %error,
                "embedding_request_retrying"
            );
            sleep(Duration::from_millis(delay_ms)).await;
            delay_ms = (delay_ms * 2).min(self.config.max_delay_ms);
        }
    }

    fn provider_name(&self) -> &'static str {
        self.inner.provider_name()
    }

    fn model_name(&self) -> &str {
        self.inner.model_name()
    }
}
