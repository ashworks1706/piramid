//! Document insert, upsert, read and delete endpoints.

use axum::extract::{Path, Query, State};
use axum::Json;

use crate::http::ApiResult;
use crate::services::api::{
    DeleteResponse, DeleteVectorsRequest, InsertRequest, InsertResponse, ListVectorsQuery,
    UpsertRequest, UpsertResponse, VectorResponse,
};
use crate::services::vectors;
use crate::state::SharedState;

/// POST /api/collections/{collection}/vectors: inserts documents, creating the collection.
pub async fn insert_vector(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Json(request): Json<InsertRequest>,
) -> ApiResult<Json<InsertResponse>> {
    Ok(Json(vectors::insert_vector(
        &state,
        &collection_name,
        request,
    )?))
}

/// POST /api/collections/{collection}/upsert: inserts or replaces one document.
pub async fn upsert_vector(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Json(request): Json<UpsertRequest>,
) -> ApiResult<Json<UpsertResponse>> {
    Ok(Json(vectors::upsert_vector(
        &state,
        &collection_name,
        request,
    )?))
}

/// GET /api/collections/{collection}/vectors/{id}: returns one document.
pub async fn get_vector(
    State(state): State<SharedState>,
    Path((collection_name, id)): Path<(String, String)>,
) -> ApiResult<Json<VectorResponse>> {
    Ok(Json(vectors::get_vector(&state, &collection_name, &id)?))
}

/// GET /api/collections/{collection}/vectors: returns one page of documents.
pub async fn list_vectors(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Query(query): Query<ListVectorsQuery>,
) -> ApiResult<Json<Vec<VectorResponse>>> {
    Ok(Json(vectors::list_vectors(
        &state,
        &collection_name,
        query,
    )?))
}

/// DELETE /api/collections/{collection}/vectors/{id}: deletes one document.
pub async fn delete_vector(
    State(state): State<SharedState>,
    Path((collection_name, id)): Path<(String, String)>,
) -> ApiResult<Json<DeleteResponse>> {
    Ok(Json(vectors::delete_vector(&state, &collection_name, &id)?))
}

/// DELETE /api/collections/{collection}/vectors: deletes documents by id.
pub async fn delete_vectors(
    State(state): State<SharedState>,
    Path(collection_name): Path<String>,
    Json(request): Json<DeleteVectorsRequest>,
) -> ApiResult<Json<DeleteResponse>> {
    Ok(Json(vectors::delete_vectors(
        &state,
        &collection_name,
        request,
    )?))
}
