//! The configuration in effect, and reloading it.

use piramid_core::error::Result;

use crate::services::api::{ConfigReloadResponse, ConfigStatusResponse};
use crate::state::SharedState;

/// The configuration in effect and the time it was last loaded.
pub fn config_status(state: &SharedState) -> Result<ConfigStatusResponse> {
    state.ensure_available()?;
    Ok(ConfigStatusResponse {
        app_config: state.current_config(),
        reloaded_at: Some(state.last_reload_unix_secs()),
    })
}

/// Reload configuration from disk and environment and return the result.
pub fn reload_config(state: &SharedState) -> Result<ConfigReloadResponse> {
    state.ensure_available()?;
    let app_config = state.reload_config()?;
    Ok(ConfigReloadResponse {
        success: true,
        reloaded_at: Some(state.last_reload_unix_secs()),
        app_config,
    })
}
