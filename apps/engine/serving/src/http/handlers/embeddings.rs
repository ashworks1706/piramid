//! Embed endpoint.

use axum::extract::{Path, State};
use axum::Json;

use crate::http::ApiResult;
use crate::services::api::{EmbedRequest, EmbedResponse};
use crate::services::embeddings;
use crate::state::SharedState;

/// POST /api/collections/{collection}/embed: embeds texts and stores them as documents.
pub async fn embed_text(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Json(request): Json<EmbedRequest>,
) -> ApiResult<Json<EmbedResponse>> {
    let response = embeddings::embed_text(&state, &collection_name, request).await?;
    Ok(Json(response))
}
