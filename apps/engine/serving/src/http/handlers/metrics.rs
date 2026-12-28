//! The metrics endpoints, as JSON and in the Prometheus text format.

use axum::extract::State;
use axum::http::header::{HeaderName, CONTENT_TYPE};
use axum::Json;
use piramid_core::observability::prometheus;

use crate::http::prometheus::render;
use crate::http::ApiResult;
use crate::services::api::MetricsResponse;
use crate::services::metrics;
use crate::state::SharedState;

/// GET /api/metrics: returns the server-wide metrics snapshot as JSON.
pub async fn metrics(State(state): State<SharedState>) -> ApiResult<Json<MetricsResponse>> {
    Ok(Json(metrics::metrics(&state)?))
}

/// Prometheus scrape endpoint, served at /metrics outside the /api prefix.
pub async fn prometheus_metrics(
    State(state): State<SharedState>,
) -> ApiResult<([(HeaderName, &'static str); 1], String)> {
    let snapshot = metrics::metrics(&state)?;
    let headers = [(CONTENT_TYPE, prometheus::CONTENT_TYPE)];
    Ok((headers, render(&snapshot)))
}
