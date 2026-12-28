//! Operations that call the configured embedding provider.

use std::sync::Arc;
use std::time::{Duration, Instant};

use piramid_core::error::{Result, ServerError};
use piramid_core::validation::invalid_request;
use piramid_core::Document;
use piramid_model::embeddings::Embedder;

use super::convert::parse_metadata_list;
use super::EMBEDDING_NOT_CONFIGURED;
use crate::services::api::{EmbedRequest, EmbedResponse};
use crate::state::SharedState;

/// Embed texts through the configured provider and store the resulting vectors.
#[tracing::instrument(
    name = "embed",
    target = "piramid::embeddings",
    skip_all,
    fields(collection = %collection_name, texts = request.texts.len())
)]
pub async fn embed_text(
    state: &SharedState,
    collection_name: &str,
    request: EmbedRequest,
) -> Result<EmbedResponse> {
    state.ensure_write_allowed()?;

    let EmbedRequest { texts, metadata } = request;
    if texts.is_empty() {
        return Err(invalid_request("texts must not be empty"));
    }
    let metadata = parse_metadata_list(metadata, texts.len(), "texts")?;

    let handle = state.get_or_create_collection(collection_name)?;
    let embedder = require_embedder(state)?;
    tracing::info!(
        target: "piramid::inference",
        collection = %collection_name,
        batch = texts.len(),
        "embed_request"
    );

    let mut embeddings = Vec::with_capacity(texts.len());
    let mut documents = Vec::with_capacity(texts.len());
    // if just one answer comes without a token count, the whole sum is None. "unknown" is better
    // than a number thats too small and looks real.
    let mut total_tokens: Option<u32> = Some(0);
    let start = Instant::now();
    for (text, metadata) in texts.into_iter().zip(metadata) {
        let response = embedder.embed(&text).await?;
        total_tokens = total_tokens
            .zip(response.tokens)
            .map(|(total, tokens)| total.saturating_add(tokens));
        embeddings.push(response.embedding.clone());
        documents.push(Document::with_metadata(response.embedding, text, metadata));
    }

    // the lock comes after all the embedding, not before. embedding can take seconds, and nobody
    // could search that long.
    let mut collection = state.write_collection(collection_name, &handle);
    let ids = collection.insert_batch(documents)?;
    state.embeddings.metrics().record(
        1,
        ids.len() as u64,
        total_tokens.map(u64::from),
        start.elapsed(),
    );

    Ok(EmbedResponse {
        ids: ids.into_iter().map(|id| id.to_string()).collect(),
        embeddings,
        total_tokens,
    })
}

/// The configured embedder, or the 503 every endpoint that needs one answers without it.
pub(super) fn require_embedder(state: &SharedState) -> Result<&Arc<dyn Embedder>> {
    state
        .embeddings
        .embedder()
        .ok_or_else(|| ServerError::ServiceUnavailable(EMBEDDING_NOT_CONFIGURED.to_string()).into())
}

/// The vector of a query text, and how long the provider took.
pub(super) struct EmbeddedQuery {
    pub(super) vector: Vec<f32>,
    pub(super) duration: Duration,
}

/// Embeds one query text and counts it in the embedding metrics.
pub(super) async fn embed_query(
    state: &SharedState,
    embedder: &Arc<dyn Embedder>,
    text: &str,
) -> Result<EmbeddedQuery> {
    let start = Instant::now();
    let response = embedder.embed(text).await?;
    let duration = start.elapsed();
    state
        .embeddings
        .metrics()
        .record(1, 1, response.tokens.map(u64::from), duration);
    Ok(EmbeddedQuery {
        vector: response.embedding,
        duration,
    })
}
