//! Ollama provider, for local embedding models.

use async_trait::async_trait;
use piramid_core::config::{EmbeddingConfig, DEFAULT_OLLAMA_BASE_URL};
use piramid_core::error::embedding::EmbeddingError;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use super::http;
use crate::embeddings::embedder::{Embedder, EmbeddingResponse, EmbeddingResult};

/// Embeds text through an Ollama server's embeddings endpoint.
pub struct OllamaEmbedder {
    client: Client,
    model: String,
    base_url: String,
    options: serde_json::Map<String, serde_json::Value>,
}

impl OllamaEmbedder {
    /// A client for the configured model. base_url is the server root; unset is localhost:11434.
    pub fn new(config: &EmbeddingConfig) -> EmbeddingResult<Self> {
        let base_url = config
            .base_url
            .clone()
            .unwrap_or_else(|| DEFAULT_OLLAMA_BASE_URL.to_string());

        Ok(Self {
            client: http::build_client(config)?,
            model: config.model.clone(),
            base_url,
            options: config
                .request_options()
                .map_err(EmbeddingError::ConfigError)?,
        })
    }
}

#[async_trait]
impl Embedder for OllamaEmbedder {
    async fn embed(&self, text: &str) -> EmbeddingResult<EmbeddingResponse> {
        let body = OllamaEmbeddingRequest {
            model: self.model.clone(),
            prompt: text.to_string(),
            options: (!self.options.is_empty()).then(|| self.options.clone()),
        };
        let request = self
            .client
            .post(format!("{}/api/embeddings", self.base_url))
            .json(&body);
        let response: OllamaEmbeddingResponse = http::send_json(request, status_error).await?;

        Ok(EmbeddingResponse {
            embedding: response.embedding,
            tokens: None, // Ollama does not report token usage
            model: self.model.clone(),
        })
    }

    fn provider_name(&self) -> &'static str {
        "ollama"
    }

    fn model_name(&self) -> &str {
        &self.model
    }
}

/// The error for a response with a failure status and its body.
fn status_error(status: reqwest::StatusCode, body: String) -> EmbeddingError {
    EmbeddingError::ApiError(format!("{status}: {body}"))
}

#[derive(Debug, Serialize)]
struct OllamaEmbeddingRequest {
    model: String,
    prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
struct OllamaEmbeddingResponse {
    embedding: Vec<f32>,
}
