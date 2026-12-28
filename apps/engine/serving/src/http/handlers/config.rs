//! Configuration status and reload endpoints.

use axum::extract::State;
use axum::Json;

use crate::http::ApiResult;
use crate::services::api::{ConfigReloadResponse, ConfigStatusResponse};
use crate::services::config;
use crate::state::SharedState;

/// GET /api/config: returns the configuration in effect.
pub async fn config_status(
    State(state): State<SharedState>,
) -> ApiResult<Json<ConfigStatusResponse>> {
    Ok(Json(config::config_status(&state)?))
}

/// POST /api/config/reload: reloads configuration from disk and environment.
pub async fn reload_config(
    State(state): State<SharedState>,
) -> ApiResult<Json<ConfigReloadResponse>> {
    Ok(Json(config::reload_config(&state)?))
}
