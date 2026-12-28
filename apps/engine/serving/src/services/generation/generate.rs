//! Starting a generation for /api/generate.

use piramid_core::error::Result;
use piramid_core::validation::invalid_request;
use piramid_model::inference::tokenizer::ChatMessage;
use piramid_model::inference::{Generation, InferenceManager};

use super::engine::{queue, require_manager};
use super::prompt::{insert_passages, passages_block, to_chat_message};
use super::retrieval::{chat_retrieval_query, retrieve};
use super::sampling::{apply_overrides, Overrides};
use crate::services::api::{GenerateRequest, MessageDto, RetrievalDto, RetrievedDto};
use crate::state::SharedState;

/// A generation admitted by the engine, and what retrieval put before it.
#[derive(Debug)]
pub struct StartedGeneration {
    /// The streamed generation.
    pub generation: Generation,
    /// Retrieval results, when retrieval ran.
    pub retrieval: Option<RetrievedDto>,
}

/// The text the model reads, and the passages retrieval put into it.
struct BuiltPrompt {
    text: String,
    retrieval: Option<RetrievedDto>,
}

/// Build the prompt of a /api/generate request, retrieve if asked, and queue the generation.
pub async fn start_generation(
    state: &SharedState,
    request: GenerateRequest,
) -> Result<StartedGeneration> {
    let manager = require_manager(state)?;
    let mut sampling = manager.defaults().clone();
    apply_overrides(
        &mut sampling,
        Overrides {
            max_new_tokens: request.max_new_tokens,
            temperature: request.temperature,
            top_p: request.top_p,
            top_k: request.top_k,
            repetition_penalty: request.repetition_penalty,
            seed: request.seed,
            stop: request.stop,
        },
    );

    let retrieval = request.retrieval.as_ref();
    let prompt = match (request.prompt, request.messages) {
        (Some(prompt), None) => build_from_prompt(state, prompt, retrieval).await?,
        (None, Some(messages)) => build_from_messages(state, &manager, messages, retrieval).await?,
        (Some(_), Some(_)) | (None, None) => {
            return Err(invalid_request("give exactly one of prompt and messages"))
        }
    };

    let generation = queue(&manager, &prompt.text, sampling).await?;
    Ok(StartedGeneration {
        generation,
        retrieval: prompt.retrieval,
    })
}

/// Puts the retrieved passages in front of a plain prompt.
async fn build_from_prompt(
    state: &SharedState,
    prompt: String,
    retrieval: Option<&RetrievalDto>,
) -> Result<BuiltPrompt> {
    let Some(retrieval) = retrieval else {
        return Ok(BuiltPrompt {
            text: prompt,
            retrieval: None,
        });
    };
    let query = retrieval.query.as_deref().unwrap_or(&prompt);
    let retrieved = retrieve(state, retrieval, query).await?;
    Ok(BuiltPrompt {
        text: format!("{}{prompt}", passages_block(&retrieved.passages)),
        retrieval: Some(retrieved),
    })
}

/// Puts the retrieved passages in a conversation, and renders it with the template of the model.
async fn build_from_messages(
    state: &SharedState,
    manager: &InferenceManager,
    messages: Vec<MessageDto>,
    retrieval: Option<&RetrievalDto>,
) -> Result<BuiltPrompt> {
    let mut messages: Vec<ChatMessage> = messages.into_iter().map(to_chat_message).collect();
    let retrieved = match retrieval {
        Some(retrieval) => {
            let query = chat_retrieval_query(retrieval, &messages)?;
            Some(retrieve(state, retrieval, query).await?)
        }
        None => None,
    };
    if let Some(retrieved) = &retrieved {
        insert_passages(&mut messages, &retrieved.passages);
    }
    Ok(BuiltPrompt {
        text: manager.render_chat(&messages)?,
        retrieval: retrieved,
    })
}
