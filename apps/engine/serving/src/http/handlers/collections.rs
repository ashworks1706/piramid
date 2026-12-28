//! Collection, compaction and index endpoints.

use axum::extract::{Path, State};
use axum::Json;

use crate::http::ApiResult;
use crate::services::api::{
    CollectionInfo, CollectionsResponse, CompactResponse, CountResponse, CreateCollectionRequest,
    DeleteCollectionResponse, IndexResponse, TrainIndexResponse,
};
use crate::services::collections;
use crate::state::SharedState;

/// GET /api/collections: lists the collections loaded in memory.
pub async fn list_collections(
    State(state): State<SharedState>,
) -> ApiResult<Json<CollectionsResponse>> {
    Ok(Json(collections::list_collections(&state)?))
}

/// POST /api/collections: creates a collection, or opens it if it already exists.
pub async fn create_collection(
    State(state): State<SharedState>,
    Json(request): Json<CreateCollectionRequest>,
) -> ApiResult<Json<CollectionInfo>> {
    Ok(Json(collections::create_collection(&state, request)?))
}

/// GET /api/collections/{collection}: returns the summary of one collection.
pub async fn get_collection(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
) -> ApiResult<Json<CollectionInfo>> {
    Ok(Json(collections::get_collection(&state, &collection_name)?))
}

/// DELETE /api/collections/{collection}: unloads a collection and removes its files.
pub async fn delete_collection(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
) -> ApiResult<Json<DeleteCollectionResponse>> {
    Ok(Json(collections::delete_collection(
        &state,
        &collection_name,
    )?))
}

/// GET /api/collections/{collection}/count: returns the number of stored documents.
pub async fn collection_count(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
) -> ApiResult<Json<CountResponse>> {
    Ok(Json(collections::collection_count(
        &state,
        &collection_name,
    )?))
}

/// GET /api/collections/{collection}/index: how the collection finds the candidates a query scores.
pub async fn index_info(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
) -> ApiResult<Json<IndexResponse>> {
    Ok(Json(collections::index_info(&state, &collection_name)?))
}

/// POST /api/collections/{collection}/index/train: trains the ivf index over every live document.
pub async fn train_index(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
) -> ApiResult<Json<TrainIndexResponse>> {
    Ok(Json(collections::train_index(&state, &collection_name)?))
}

/// POST /api/collections/{collection}/compact: rewrites the record store without dead entries.
pub async fn compact_collection(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
) -> ApiResult<Json<CompactResponse>> {
    Ok(Json(collections::compact_collection(
        &state,
        &collection_name,
    )?))
}
