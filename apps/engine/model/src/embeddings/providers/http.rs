//! The http parts every remote provider shares: a client with a timeout, and one json call.

use std::time::Duration;

use piramid_core::config::EmbeddingConfig;
use piramid_core::error::embedding::EmbeddingError;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;

use crate::embeddings::embedder::EmbeddingResult;

/// A client that gives up after the configured timeout, or never when none is configured.
pub(super) fn build_client(config: &EmbeddingConfig) -> EmbeddingResult<Client> {
    let Some(timeout_secs) = config.timeout else {
        return Ok(Client::new());
    };
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|error| EmbeddingError::RequestFailed(error.to_string()))
}

/// Send a request and decode its json response. A failure status becomes an error through
/// status_error, which gets the status and the body.
pub(super) async fn send_json<T: DeserializeOwned>(
    request: RequestBuilder,
    status_error: impl Fn(StatusCode, String) -> EmbeddingError,
) -> EmbeddingResult<T> {
    let response = request
        .send()
        .await
        .map_err(|error| EmbeddingError::RequestFailed(error.to_string()))?;

    let status = response.status();
    if !status.is_success() {
        let body = response
            .text()
            .await
            .unwrap_or_else(|error| format!("<body unreadable: {error}>"));
        return Err(status_error(status, body));
    }

    response
        .json()
        .await
        .map_err(|error| EmbeddingError::InvalidResponse(error.to_string()))
}
