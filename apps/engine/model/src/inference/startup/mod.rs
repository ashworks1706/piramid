//! Starting the engine: load the model, size its cache, and run the engine thread.

use std::path::Path;
use std::sync::Arc;

use piramid_core::config::InferenceConfig;
use piramid_core::stats::InferenceMetrics;
use piramid_hardware::gpu::{GpuManager, Reservation};
use tokio::sync::mpsc;

use crate::fusion::RetrievalHook;
use crate::inference::architecture::ModelSpec;
use crate::inference::batching::worker::Command;
use crate::inference::tokenizer::Tokenizer;

#[cfg(feature = "inference-candle")]
mod candle;
#[cfg(not(feature = "inference-candle"))]
mod unavailable;

#[cfg(feature = "inference-candle")]
pub use candle::eos_set;
#[cfg(feature = "inference-candle")]
pub(super) use candle::start;
#[cfg(not(feature = "inference-candle"))]
pub(super) use unavailable::start;

/// What starting an engine needs.
#[cfg_attr(
    not(feature = "inference-candle"),
    allow(dead_code, reason = "only the candle runtime reads it")
)]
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
