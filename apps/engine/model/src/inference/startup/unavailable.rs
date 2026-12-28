//! The engine start of a build without a model runtime.

use piramid_core::error::InferenceError;

use super::{EngineSetup, RunningEngine};

/// Refuse to start.
pub(crate) fn start(_setup: EngineSetup<'_>) -> Result<RunningEngine, InferenceError> {
    Err(InferenceError::Unavailable(
        "runtime.inference.enabled needs a build with the inference-candle feature".to_string(),
    ))
}
