//! The loaded model, and handing it a prompt.

use std::sync::Arc;

use piramid_core::config::SamplingConfig;
use piramid_core::error::{Result, ServerError};
use piramid_model::inference::{Generation, InferenceManager};

use crate::services::api::ModelResponse;
use crate::state::SharedState;

/// Error message for a generation request when no model is loaded.
pub const INFERENCE_NOT_ENABLED: &str =
    "no model is loaded; set runtime.inference.enabled with a model_path and restart";

/// What is loaded.
pub fn model(state: &SharedState) -> Result<ModelResponse> {
    let info = require_manager(state)?.info();
    Ok(ModelResponse {
        name: info.name,
        architecture: info.architecture,
        device: info.device,
        max_sequence_length: info.max_sequence_length,
        hook: info.hook,
    })
}

/// The loaded model, or 503 when there is none.
pub(super) fn require_manager(state: &SharedState) -> Result<Arc<InferenceManager>> {
    state.ensure_available()?;
    state
        .inference
        .clone()
        .ok_or_else(|| ServerError::ServiceUnavailable(INFERENCE_NOT_ENABLED.to_string()).into())
}

/// Turns the prompt into tokens and puts it in the queue of the engine.
pub(super) async fn queue(
    manager: &InferenceManager,
    prompt: &str,
    sampling: SamplingConfig,
) -> Result<Generation> {
    let tokens = manager.tokenize(prompt)?;
    Ok(manager.generate(tokens, sampling).await?)
}
