//! One forward step as the model sees it: all tokens in one row, and a note per sequence.

use candle_core::{DType, Device, Module, Tensor};
use piramid_core::error::InferenceError;

use super::QwenModel;
use crate::inference::architecture::{StepBatch, StepSequence};
use crate::inference::backends::candle::runtime::candle_error;

// slots 16,17,18,19 can be copied in one go. so instead of 4 copies its 1.
/// Consecutive tokens of one sequence written to consecutive cache slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteRun {
    /// First cache slot written.
    pub slot: usize,
    /// Index of the first token within the sequence.
    pub token: usize,
    /// Tokens in the run.
    pub len: usize,
}

/// Where one sequence sits in the long row of tokens, and what its attention needs.
pub(super) struct SequencePass {
    /// Index of its first token in the row.
    pub offset: usize,
    /// Tokens computed for it in this step.
    pub len: usize,
    /// Where its new keys and values go in the cache.
    pub write_runs: Vec<WriteRun>,
    /// The cache slots of everything it can look at.
    pub context: Tensor,
    /// Rotation cosines of its positions.
    pub cos: Tensor,
    /// Rotation sines of its positions.
    pub sin: Tensor,
    /// Hides later tokens from earlier ones. None for a single token.
    pub mask: Option<Tensor>,
    /// Whether the step returns logits for its last token.
    pub logits: bool,
}

/// Hidden states and per-sequence bookkeeping for one forward step.
pub struct QwenPass {
    pub(super) hidden: Tensor,
    pub(super) sequences: Vec<SequencePass>,
}

impl std::fmt::Debug for QwenPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenPass")
            .field("sequences", &self.sequences.len())
            .finish_non_exhaustive()
    }
}

impl QwenModel {
    /// Check a batch against the model and the cache, and embed its tokens into hidden states.
    pub(super) fn prepare(&self, batch: &StepBatch) -> Result<QwenPass, InferenceError> {
        let Some(keys) = self.keys.first() else {
            return Err(InferenceError::Runtime(
                "cache storage is not allocated".to_string(),
            ));
        };
        let cache_slots = keys.dim(0).map_err(candle_error)?;

        let mut tokens = Vec::with_capacity(batch.tokens());
        let mut sequences = Vec::with_capacity(batch.sequences.len());
        for step in &batch.sequences {
            validate_step(step, cache_slots, self.spec.max_position_embeddings)?;
            let offset = tokens.len();
            tokens.extend_from_slice(&step.tokens);
            sequences.push(self.sequence_pass(step, offset).map_err(candle_error)?);
        }
        let hidden = Tensor::from_slice(&tokens, (1, tokens.len()), &self.device)
            .and_then(|ids| self.embed.forward(&ids))
            .map_err(candle_error)?;
        Ok(QwenPass { hidden, sequences })
    }

    /// What attention needs to know about one sequence whose tokens start at offset in the row.
    fn sequence_pass(
        &self,
        step: &StepSequence,
        offset: usize,
    ) -> candle_core::Result<SequencePass> {
        let len = step.tokens.len();
        let context =
            Tensor::from_slice(&step.context_slots, step.context_slots.len(), &self.device)?;
        // one token alone has nobody after it, so there is nothing to hide.
        let mask = if len > 1 {
            Some(causal_mask(len, step.start, self.dtype, &self.device)?)
        } else {
            None
        };
        Ok(SequencePass {
            offset,
            len,
            write_runs: runs(&step.write_slots),
            context,
            cos: self.cos.narrow(0, step.start, len)?,
            sin: self.sin.narrow(0, step.start, len)?,
            mask,
            logits: step.logits,
        })
    }
}

/// Refuse a step sequence whose tokens, slots and positions do not fit together or fit the model.
fn validate_step(
    step: &StepSequence,
    cache_slots: usize,
    max_positions: usize,
) -> Result<(), InferenceError> {
    let len = step.tokens.len();
    let end = step.start + len;
    if len == 0 {
        return Err(InferenceError::Runtime(
            "a step sequence has no tokens".to_string(),
        ));
    }
    if step.write_slots.len() != len || step.context_slots.len() != end {
        return Err(InferenceError::Runtime(format!(
            "a step sequence of {len} tokens at {} has {} write slots and {} context slots",
            step.start,
            step.write_slots.len(),
            step.context_slots.len()
        )));
    }
    if end > max_positions {
        return Err(InferenceError::InvalidRequest(format!(
            "position {end} exceeds the model limit of {max_positions}"
        )));
    }
    let mut slots = step.context_slots.iter().chain(&step.write_slots);
    if let Some(slot) = slots.find(|&&slot| slot as usize >= cache_slots) {
        return Err(InferenceError::Runtime(format!(
            "slot {slot} is outside the {cache_slots} slot cache"
        )));
    }
    Ok(())
}

// 0 = you can look, -infinity = you cant. why infinity? it gets added to the score, and softmax
// makes exactly 0% out of it. with 3 tokens:
// [0, -inf, -inf]
// [0,   0,  -inf]
// [0,   0,    0 ]
/// What is added to the scores of len new tokens that follow start cached ones.
fn causal_mask(
    len: usize,
    start: usize,
    dtype: DType,
    device: &Device,
) -> candle_core::Result<Tensor> {
    let context = start + len;
    let values: Vec<f32> = (0..len)
        .flat_map(|row| {
            (0..context).map(move |column| {
                if column <= start + row {
                    0.0
                } else {
                    f32::NEG_INFINITY
                }
            })
        })
        .collect();
    Tensor::from_vec(values, (len, context), device)?.to_dtype(dtype)
}

// example: slots [4, 5, 6, 20, 21] -> (slot 4, 3 long), (slot 20, 2 long).
/// Contiguous runs of slots, each starting at a slot and a token index.
pub fn runs(slots: &[u32]) -> Vec<WriteRun> {
    let mut runs: Vec<WriteRun> = Vec::new();
    for (token, &slot) in slots.iter().enumerate() {
        let slot = slot as usize;
        match runs.last_mut() {
            Some(run) if run.slot + run.len == slot && run.token + run.len == token => {
                run.len += 1;
            }
            _ => runs.push(WriteRun {
                slot,
                token,
                len: 1,
            }),
        }
    }
    runs
}
