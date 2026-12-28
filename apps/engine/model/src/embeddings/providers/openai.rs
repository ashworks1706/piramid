//! The OpenAI embeddings wire format; works with any server speaking the same protocol.

use async_trait::async_trait;
use piramid_core::config::{EmbeddingConfig, DEFAULT_OPENAI_BASE_URL};
use piramid_core::error::embedding::EmbeddingError;
use reqwest::Client;
use serde::Deserialize;

use super::http;
use crate::embeddings::embedder::{Embedder, EmbeddingResponse, EmbeddingResult};

/// Embeds text through an endpoint speaking the OpenAI embeddings format.
pub struct OpenAIEmbedder {
    client: Client,
    api_key: Option<String>,
    model: String,
    base_url: String,
    options: serde_json::Map<String, serde_json::Value>,
}

impl OpenAIEmbedder {
    /// A client for the configured model; unset base_url falls back to the OpenAI endpoint.
    pub fn new(config: &EmbeddingConfig) -> EmbeddingResult<Self> {
        let base_url = config
            .base_url
            .clone()
            .unwrap_or_else(|| DEFAULT_OPENAI_BASE_URL.to_string());

        Ok(Self {
            client: http::build_client(config)?,
            api_key: config.api_key.clone(),
            model: config.model.clone(),
            base_url,
            options: config
                .request_options()
                .map_err(EmbeddingError::ConfigError)?,
        })
    }

    // our three fields go in last, so they win.
    /// The JSON body for one text: the configured options, then the fields the provider sets.
    pub fn request_body(&self, text: &str) -> serde_json::Map<String, serde_json::Value> {
        let mut body = self.options.clone();
        body.insert("model".into(), self.model.clone().into());
        body.insert("input".into(), text.into());
        body.insert("encoding_format".into(), "float".into());
        body
    }
}

#[async_trait]
impl Embedder for OpenAIEmbedder {
    async fn embed(&self, text: &str) -> EmbeddingResult<EmbeddingResponse> {
        let mut request = self
            .client
            .post(&self.base_url)
            .json(&self.request_body(text));
        if let Some(key) = &self.api_key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let response: OpenAIEmbeddingResponse = http::send_json(request, status_error).await?;

        let first = response.data.into_iter().next().ok_or_else(|| {
            EmbeddingError::InvalidResponse("No embeddings in response".to_string())
        })?;
        Ok(EmbeddingResponse {
            embedding: first.embedding,
            tokens: Some(response.usage.total_tokens),
            model: response.model,
        })
    }

    fn provider_name(&self) -> &'static str {
        "openai"
    }

    fn model_name(&self) -> &str {
        &self.model
    }
}

// this decides if we try again. 400 -> the text itself is the problem, dont. 429 -> too fast,
// wait and try again.
/// The error for a response with a failure status and its body.
pub fn status_error(status: reqwest::StatusCode, body: String) -> EmbeddingError {
    match status.as_u16() {
        400 | 422 => EmbeddingError::InvalidInput(format!("{status}: {body}")),
        401 => EmbeddingError::AuthenticationFailed(body),
        404 => EmbeddingError::InvalidModel(format!("{status}: {body}")),
        429 => EmbeddingError::RateLimitExceeded,
        _ => EmbeddingError::ApiError(format!("{status}: {body}")),
    }
}

#[derive(Debug, Deserialize)]
struct OpenAIEmbeddingResponse {
    data: Vec<EmbeddingData>,
    model: String,
    usage: Usage,
}

#[derive(Debug, Deserialize)]
struct EmbeddingData {
    embedding: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct Usage {
    total_tokens: u32,
}
