//! The retrieval seam: the trait a forward-pass driver calls into.

// this is the interesting experiment of piramid, so lets go slow.
//
// normal rag: search first, paste the text in the prompt, then generate. so the model gets one
// chance to look something up, before it even started thinking.
// the idea here: let it look things up while its generating. like an open book exam, you can go
// back to the book in the middle of a sentence.
//
// this file is only the socket for it. when can a search start, and what can it touch? how the
// result gets mixed into the model is up to whoever writes the plug. right now the only plug is
// the one that does nothing.

use piramid_core::error::Result;
use piramid_hardware::gpu::{DeviceBuffer, Stream};

/// Where in the forward pass a hook is being invoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrievalPoint {
    /// Before the first decoder layer, once per sequence.
    SequenceStart,
    /// Chunk boundary during decoding.
    ChunkBoundary {
        /// Zero-based index of the chunk that just ended.
        chunk: usize,
    },
    /// Before a specific decoder layer.
    LayerEntry {
        /// Zero-based decoder layer index.
        layer: usize,
    },
}

// hidden state = what the model is "thinking" for a token, one long row of numbers. on the gpu we
// hand out the gpu memory directly. copying it to the cpu and back for every lookup would eat
// everything we win.
/// Where the hidden state for the current position lives.
#[derive(Debug)]
pub enum HiddenState<'a> {
    /// Host memory, laid out as batch by hidden_dim. The CPU path.
    Host(&'a mut [f32]),
    /// Device memory, same layout. Fusing into this must stay on the device.
    Device(&'a mut DeviceBuffer<f32>),
}

/// Read-only view handed to [RetrievalHook::launch]. No access to the hidden state.
#[derive(Debug)]
pub struct RetrievalRequest<'a> {
    /// Where in the pass this invocation sits.
    pub point: RetrievalPoint,
    /// Tokens generated so far, for building a retrieval query.
    pub tokens: &'a [u32],
    /// Width of the hidden dimension.
    pub hidden_dim: usize,
    /// The stream that model work is queued on, when running on a device.
    pub stream: Option<&'a Stream>,
}

/// Mutable view of the forward pass, handed to [PendingRetrieval::join] when the result is needed.
#[derive(Debug)]
pub struct ForwardContext<'a> {
    /// Where in the pass this invocation sits.
    pub point: RetrievalPoint,
    /// Hidden state for the current position.
    pub hidden: HiddenState<'a>,
    /// Width of the hidden dimension.
    pub hidden_dim: usize,
    /// The stream that model work is queued on, when running on a device.
    pub stream: Option<&'a Stream>,
}

/// Retrieval that has been started and not yet fused.
pub trait PendingRetrieval: Send {
    /// Waits for the result and fuses it into the hidden state carried by ctx.
    fn join(self: Box<Self>, ctx: &mut ForwardContext<'_>) -> Result<()>;
}

// why launch and join, and not one function? because a search takes time, and the gpu could do
// something useful meanwhile. launch = put the pizza in the oven, join = take it out when you
// need it. one function would mean standing in front of the oven.
// today we still join right after launch, so nothing overlaps yet. but the shape is ready for it.
/// A retrieval strategy that participates in the forward pass.
pub trait RetrievalHook: Send + Sync {
    /// Name for logs and configuration.
    fn name(&self) -> &'static str;

    /// Whether this hook runs at the given point.
    fn wants(&self, point: RetrievalPoint) -> bool;

    /// Start retrieval. Must return without waiting for the result.
    fn launch(&self, request: &RetrievalRequest<'_>) -> Result<Box<dyn PendingRetrieval>>;
}

// also needed for honest measuring: run the same model with "nothing" plugged in and compare.
/// A hook that never fires; the default and the control arm for fusion benchmarks.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopRetrievalHook;

impl RetrievalHook for NoopRetrievalHook {
    fn name(&self) -> &'static str {
        "noop"
    }

    fn wants(&self, _point: RetrievalPoint) -> bool {
        false
    }

    fn launch(&self, _request: &RetrievalRequest<'_>) -> Result<Box<dyn PendingRetrieval>> {
        Ok(Box::new(NoopPending))
    }
}

/// The pending half of [NoopRetrievalHook]; joining it leaves the pass untouched.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopPending;

impl PendingRetrieval for NoopPending {
    fn join(self: Box<Self>, _ctx: &mut ForwardContext<'_>) -> Result<()> {
        Ok(())
    }
}
