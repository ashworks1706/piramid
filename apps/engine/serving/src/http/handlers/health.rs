//! Liveness, readiness and embedding availability endpoints.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;

use crate::http::ApiResult;
use crate::services::api::{HealthResponse, ReadyzResponse};
use crate::services::health;
use crate::state::SharedState;

/// GET /api/health: reports that the process is up.
pub async fn health() -> Json<HealthResponse> {
    Json(health::health())
}

/// GET /api/readyz: reports readiness and the health of every collection.
pub async fn readyz(State(state): State<SharedState>) -> ApiResult<Json<ReadyzResponse>> {
    Ok(Json(health::readyz(&state)?))
}

/// GET /api/health/embeddings: 200 when an embedding provider is configured, 503 otherwise.
pub async fn health_embeddings(State(state): State<SharedState>) -> StatusCode {
    if health::embeddings_available(&state) {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}
