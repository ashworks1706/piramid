//! Vector, range and text search endpoints.

use axum::extract::{Extension, Path, State};
use axum::Json;

use crate::http::request_id::RequestId;
use crate::http::ApiResult;
use crate::services::api::{RangeSearchRequest, SearchRequest, SearchResponse, TextSearchRequest};
use crate::services::search;
use crate::state::SharedState;

/// POST /api/collections/{collection}/search: searches with one or more query vectors.
pub async fn search_vectors(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Extension(request_id): Extension<RequestId>,
    Json(request): Json<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    let response = search::search_vectors(&state, &collection_name, &request_id.0, request)?;
    Ok(Json(response))
}

/// POST /api/collections/{collection}/search/range: returns every document scoring at least
/// min_score, up to k per query.
pub async fn range_search_vectors(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Extension(request_id): Extension<RequestId>,
    Json(request): Json<RangeSearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    let response = search::range_search_vectors(&state, &collection_name, &request_id.0, request)?;
    Ok(Json(response))
}

/// POST /api/collections/{collection}/search/text: embeds a query text and searches with it.
pub async fn search_by_text(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Extension(request_id): Extension<RequestId>,
    Json(request): Json<TextSearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    let response = search::search_by_text(&state, &collection_name, &request_id.0, request).await?;
    Ok(Json(response))
}
