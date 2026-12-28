//! Starting a generation for the OpenAI-compatible /v1/chat/completions.

use piramid_core::error::{PiramidError, Result, ServerError};
use piramid_core::validation::invalid_request;
use piramid_model::inference::tokenizer::ChatMessage;
use piramid_model::inference::Generation;

use super::engine::{queue, require_manager};
use super::sampling::{apply_overrides, Overrides};
use crate::services::api::{
    ChatCompletionRequest, OpenAiContent, OpenAiContentPart, OpenAiMessage, OpenAiStop,
};
use crate::state::SharedState;

/// A chat completion admitted by the engine.
#[derive(Debug)]
pub struct StartedChatCompletion {
    /// Name of the model that answers.
    pub model: String,
    /// The streamed generation.
    pub generation: Generation,
}

/// Queue an OpenAI chat completion.
pub async fn start_chat_completion(
    state: &SharedState,
    request: ChatCompletionRequest,
) -> Result<StartedChatCompletion> {
    let manager = require_manager(state)?;
    let model = manager.info().name;
    ensure_model_loaded(&request.model, &model)?;
    ensure_supported(&request)?;

    let messages = request
        .messages
        .into_iter()
        .map(parse_message)
        .collect::<Result<Vec<_>>>()?;
    let mut sampling = manager.defaults().clone();
    apply_overrides(
        &mut sampling,
        Overrides {
            max_new_tokens: request.max_tokens.or(request.max_completion_tokens),
            temperature: request.temperature,
            top_p: request.top_p,
            top_k: None,
            repetition_penalty: None,
            seed: request.seed,
            stop: request.stop.map(parse_stop),
        },
    );

    let prompt = manager.render_chat(&messages)?;
    let generation = queue(&manager, &prompt, sampling).await?;
    Ok(StartedChatCompletion { model, generation })
}

fn ensure_model_loaded(requested: &str, loaded: &str) -> Result<()> {
    if requested == loaded {
        return Ok(());
    }
    // we could just answer with the model we have. but then somebody asks for a big model, gets a
    // small one, and thinks the big one is bad.
    Err(ServerError::NotFound(format!(
        "model {requested} is not loaded; this server serves {loaded}"
    ))
    .into())
}

// same idea: say no instead of ignoring it quietly. n = 1 or a penalty of 0 is ok, because thats
// what we do anyway.
/// Error for a chat completion field set to a value this server does not serve.
pub fn ensure_supported(request: &ChatCompletionRequest) -> Result<()> {
    if request.n.is_some_and(|count| count != 1) {
        return Err(unsupported_error("n other than 1"));
    }
    if request
        .frequency_penalty
        .is_some_and(|penalty| penalty != 0.0)
    {
        return Err(unsupported_error("frequency_penalty"));
    }
    if request
        .presence_penalty
        .is_some_and(|penalty| penalty != 0.0)
    {
        return Err(unsupported_error("presence_penalty"));
    }
    if request.user.is_some() {
        return Err(unsupported_error("user"));
    }
    if request.max_tokens.is_some() && request.max_completion_tokens.is_some() {
        return Err(invalid_request(
            "give max_tokens or max_completion_tokens, not both",
        ));
    }
    Ok(())
}

fn unsupported_error(what: &str) -> PiramidError {
    invalid_request(format!("{what} is not supported"))
}

fn parse_message(message: OpenAiMessage) -> Result<ChatMessage> {
    if message.name.is_some() {
        return Err(unsupported_error("a message name"));
    }
    let content = match message.content {
        OpenAiContent::Text(text) => text,
        OpenAiContent::Parts(parts) => join_text_parts(parts)?,
    };
    Ok(ChatMessage {
        role: message.role,
        content,
    })
}

/// The text of a message sent in parts, refusing every part that is not text.
fn join_text_parts(parts: Vec<OpenAiContentPart>) -> Result<String> {
    let mut joined = String::new();
    for part in parts {
        match (part.kind.as_str(), part.text) {
            ("text", Some(text)) => joined.push_str(&text),
            (kind, _) => return Err(unsupported_error(&format!("content part {kind}"))),
        }
    }
    Ok(joined)
}

fn parse_stop(stop: OpenAiStop) -> Vec<String> {
    match stop {
        OpenAiStop::One(stop) => vec![stop],
        OpenAiStop::Many(stops) => stops,
    }
}
