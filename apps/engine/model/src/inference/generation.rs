//! A generation in flight and the completion it ends in.

use piramid_core::error::InferenceError;
use tokio::sync::mpsc;

use crate::inference::batching::{FinishReason, GenerationEvent, Usage};

/// A generation in flight: its events arrive in order and end with Finished or Failed.
#[derive(Debug)]
pub struct Generation {
    /// Identifier within the engine.
    pub id: u64,
    /// Tokens in the prompt.
    pub prompt_tokens: usize,
    pub(super) events: mpsc::UnboundedReceiver<GenerationEvent>,
}

/// A generation read to its end.
#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    /// The generated text.
    pub text: String,
    /// The generated token ids.
    pub tokens: Vec<u32>,
    /// Why it ended.
    pub reason: FinishReason,
    /// Counts and timings.
    pub usage: Usage,
}

impl Generation {
    /// The next event, or None once the stream has ended.
    pub async fn next(&mut self) -> Option<GenerationEvent> {
        self.events.recv().await
    }

    /// Read every event and return the whole completion.
    pub async fn collect(mut self) -> Result<Completion, InferenceError> {
        let mut text = String::new();
        let mut tokens = Vec::new();
        while let Some(event) = self.events.recv().await {
            match event {
                GenerationEvent::Token { token, text: delta } => {
                    tokens.push(token);
                    text.push_str(&delta);
                }
                GenerationEvent::Finished { reason, usage } => {
                    return Ok(Completion {
                        text,
                        tokens,
                        reason,
                        usage,
                    })
                }
                GenerationEvent::Failed(error) => return Err(error),
            }
        }
        Err(InferenceError::Stopped(
            "the engine ended the generation without a result".to_string(),
        ))
    }
}
