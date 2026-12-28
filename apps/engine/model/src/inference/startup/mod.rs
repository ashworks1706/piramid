//! Starting the engine: load the model, size its cache, and run the engine thread.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use piramid_core::config::InferenceConfig;
use piramid_core::error::InferenceError;
use piramid_core::stats::InferenceMetrics;
use piramid_hardware::gpu::{GpuManager, Reservation};
use tokio::sync::mpsc;

use crate::fusion::RetrievalHook;
use crate::inference::architecture::ModelSpec;
use crate::inference::batching::worker::Command;
use crate::inference::tokenizer::Tokenizer;

mod unavailable;

pub(super) use unavailable::start;

/// The token ids that end a generation: the checkpoint's plus the chat template's eos_token.
pub fn eos_set(
    checkpoint: &[u32],
    eos_text: Option<&str>,
    tokenizer: &dyn Tokenizer,
) -> Result<HashSet<u32>, InferenceError> {
    let mut ids: HashSet<u32> = checkpoint.iter().copied().collect();
    if let Some(text) = eos_text {
        let id = tokenizer.token_id(text).ok_or_else(|| {
            InferenceError::Load(format!(
                "tokenizer_config.json eos_token {text} is not in the tokenizer vocabulary"
            ))
        })?;
        ids.insert(id);
    }
    if ids.is_empty() {
        return Err(InferenceError::Load(
            "the checkpoint names no end-of-sequence token".to_string(),
        ));
    }
    Ok(ids)
}

/// What starting an engine needs.
#[allow(dead_code, reason = "custom decoder backend is not wired yet")]
pub(super) struct EngineSetup<'a> {
    /// The inference settings.
    pub config: &'a InferenceConfig,
    /// The checkpoint directory.
    pub dir: &'a Path,
    /// The directory of tokenizer.json.
    pub tokenizer_dir: &'a Path,
    /// What the checkpoint declares.
    pub spec: ModelSpec,
    /// The device, named cpu or cuda:N.
    pub device: &'a str,
    /// The GPU opened at startup, if the profile has one.
    pub gpu: Option<&'a GpuManager>,
    /// The end-of-sequence token text of the chat template.
    pub eos_text: Option<&'a str>,
    /// The retrieval hook the forward pass consults.
    pub hook: Arc<dyn RetrievalHook>,
}

/// An engine thread and the handles to talk to it.
pub(super) struct RunningEngine {
    /// Converts between text and tokens.
    pub tokenizer: Arc<dyn Tokenizer>,
    /// Counters and gauges the thread writes.
    pub metrics: Arc<InferenceMetrics>,
    /// Where commands go.
    pub commands: mpsc::UnboundedSender<Command>,
    /// The thread itself.
    pub thread: std::thread::JoinHandle<()>,
    /// Pages in the key/value cache.
    pub kv_blocks: usize,
    /// Device memory held for the weights and the cache.
    pub reservations: Vec<Reservation>,
}
