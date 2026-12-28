//! The contract between the engine and a loaded model, and the batch one step runs.

use piramid_core::error::InferenceError;
use piramid_hardware::gpu::Stream;

use super::ModelSpec;
use crate::fusion::HiddenState;
use crate::inference::kv_cache::KvLayout;

// write_slots = where do the new tokens go in the cache? context_slots = where are all the tokens
// i can look at, old ones and new ones?
/// One sequence's part of a forward step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepSequence {
    /// Tokens computed in this step.
    pub tokens: Vec<u32>,
    /// Position of the first token.
    pub start: usize,
    /// Cache slot each token's key and value are written to, one per token.
    pub write_slots: Vec<u32>,
    /// Cache slots of every position from zero through the last token, in order.
    pub context_slots: Vec<u32>,
    /// Whether the step returns logits for the last token.
    pub logits: bool,
}

/// Every sequence computed in one forward step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepBatch {
    /// Sequences in the order their logits are returned.
    pub sequences: Vec<StepSequence>,
}

impl StepBatch {
    /// Tokens computed across the batch.
    pub fn tokens(&self) -> usize {
        self.sequences
            .iter()
            .map(|sequence| sequence.tokens.len())
            .sum()
    }
}

/// Receives the hidden states of one sequence, and the device stream when they live on a device.
pub type HiddenVisitor<'v> =
    dyn FnMut(HiddenState<'_>, Option<&Stream>) -> Result<(), InferenceError> + 'v;

// why not one function "run the model"? because we want to be able to jump in between the layers,
// thats where the hook sits. so its: begin, layer, layer, layer, ..., finish.
/// A loaded model that a driver runs one decoder layer at a time.
pub trait DecoderModel: Send {
    /// State carried through one forward step: hidden states and per-step bookkeeping.
    type Pass;

    /// What the checkpoint declares.
    fn spec(&self) -> &ModelSpec;

    /// Shape of the cache as this model stores it.
    fn kv_layout(&self) -> KvLayout;

    /// The stream the model's device work is queued on. None on the CPU.
    fn stream(&self) -> Option<&Stream>;

    /// Allocate cache storage for slots tokens, replacing any held before.
    fn allocate_cache(&mut self, slots: usize) -> Result<(), InferenceError>;

    /// Embed the batch's tokens into hidden states.
    fn begin(&mut self, batch: &StepBatch) -> Result<Self::Pass, InferenceError>;

    /// Run one decoder layer over the pass, writing its keys and values to the cache.
    fn layer(&mut self, pass: &mut Self::Pass, layer: usize) -> Result<(), InferenceError>;

    /// Hand one sequence's hidden states to visit, which may change them, plus the device stream.
    fn with_hidden(
        &mut self,
        pass: &mut Self::Pass,
        sequence: usize,
        visit: &mut HiddenVisitor<'_>,
    ) -> Result<(), InferenceError>;

    /// Normalise and project, returning the last-token logits of every sequence that asked.
    fn finish(&mut self, pass: Self::Pass) -> Result<Vec<Vec<f32>>, InferenceError>;

    /// Like finish but returns the hidden state instead of running the output projection.
    fn pool(&mut self, pass: Self::Pass) -> Result<Vec<Vec<f32>>, InferenceError>;
}
