//! /v1/models and /v1/chat/completions, in the shapes OpenAI clients expect.

use axum::extract::State;
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::stream::{self, Stream};
use piramid_model::inference::batching::GenerationEvent;
use piramid_model::inference::Generation;

use super::sse::{sse_response, SseItem};
use crate::http::ApiResult;
use crate::services::api::{
    ChatCompletionChunk, ChatCompletionRequest, ChatCompletionResponse, OpenAiChoice,
    OpenAiChunkChoice, OpenAiDelta, OpenAiModel, OpenAiModelList, OpenAiResponseMessage,
    OpenAiUsage,
};
use crate::services::generation;
use crate::state::SharedState;

/// Role of every message the model writes.
const ASSISTANT_ROLE: &str = "assistant";

/// GET /v1/models: the loaded model in OpenAI form.
pub async fn openai_models(State(state): State<SharedState>) -> ApiResult<Json<OpenAiModelList>> {
    let model = generation::model(&state)?;
    Ok(Json(OpenAiModelList {
        object: "list",
        data: vec![OpenAiModel {
            id: model.name,
            object: "model",
            created: state.inference_loaded_at,
            owned_by: "piramid",
        }],
    }))
}

/// POST /v1/chat/completions: an OpenAI-compatible chat completion.
pub async fn openai_chat_completions(
    State(state): State<SharedState>,
    Json(request): Json<ChatCompletionRequest>,
) -> ApiResult<Response> {
    let wants_stream = request.stream;
    let wants_usage = request
        .stream_options
        .as_ref()
        .is_some_and(|options| options.include_usage);

    let started = generation::start_chat_completion(&state, request).await?;
    let header = CompletionHeader {
        id: format!("chatcmpl-{}", started.generation.id),
        model: started.model,
        created: piramid_core::clock::unix_secs()?,
    };
    if wants_stream {
        let chunks = completion_chunks(header, started.generation, wants_usage);
        return Ok(sse_response(chunks));
    }

    let completion = started.generation.collect().await?;
    Ok(Json(ChatCompletionResponse {
        id: header.id,
        object: "chat.completion",
        created: header.created,
        model: header.model,
        choices: vec![OpenAiChoice {
            index: 0,
            message: OpenAiResponseMessage {
                role: ASSISTANT_ROLE,
                content: completion.text,
            },
            finish_reason: completion.reason.as_str(),
        }],
        usage: generation::usage_to_openai(&completion.usage),
    })
    .into_response())
}

// openai repeats id, model and time in every single chunk. so keep them once here.
/// Fields shared by every chunk of one completion.
struct CompletionHeader {
    id: String,
    model: String,
    created: u64,
}

impl CompletionHeader {
    /// A chunk that carries a piece of the answer.
    fn choice_chunk(&self, delta: OpenAiDelta, finish_reason: Option<&'static str>) -> SseItem {
        let choice = OpenAiChunkChoice {
            index: 0,
            delta,
            finish_reason,
        };
        self.chunk(vec![choice], None)
    }

    /// The chunk after the answer that carries only the token counts.
    fn usage_chunk(&self, usage: OpenAiUsage) -> SseItem {
        self.chunk(Vec::new(), Some(usage))
    }

    fn chunk(&self, choices: Vec<OpenAiChunkChoice>, usage: Option<OpenAiUsage>) -> SseItem {
        Event::default().json_data(ChatCompletionChunk {
            id: &self.id,
            object: "chat.completion.chunk",
            created: self.created,
            model: &self.model,
            choices,
            usage,
        })
    }
}

// a stream has to know where it is, so its a little state machine:
// streaming -> (usage) -> done -> ended
// an openai client only knows its over when it sees the text [DONE], so that one needs its own
// step.
enum StreamState {
    Streaming {
        generation: Generation,
        is_first: bool,
    },
    Usage(OpenAiUsage),
    Done,
    Ended,
}

fn completion_chunks(
    header: CompletionHeader,
    generation: Generation,
    wants_usage: bool,
) -> impl Stream<Item = SseItem> {
    let start = StreamState::Streaming {
        generation,
        is_first: true,
    };
    stream::unfold((header, start), move |(header, state)| async move {
        let (chunk, next_state) = match state {
            StreamState::Streaming {
                generation,
                is_first,
            } => next_generation_chunk(&header, generation, is_first, wants_usage).await?,
            StreamState::Usage(usage) => (header.usage_chunk(usage), StreamState::Done),
            StreamState::Done => (Ok(Event::default().data("[DONE]")), StreamState::Ended),
            StreamState::Ended => return None,
        };
        Some((chunk, (header, next_state)))
    })
}

/// Waits for the next event of the generation, and says what follows it. None when it was dropped.
async fn next_generation_chunk(
    header: &CompletionHeader,
    mut generation: Generation,
    is_first: bool,
    wants_usage: bool,
) -> Option<(SseItem, StreamState)> {
    // only the first chunk says who is talking.
    let role = is_first.then_some(ASSISTANT_ROLE);
    match generation.next().await? {
        GenerationEvent::Token { text, .. } => {
            let delta = OpenAiDelta {
                role,
                content: Some(text),
            };
            let next_state = StreamState::Streaming {
                generation,
                is_first: false,
            };
            Some((header.choice_chunk(delta, None), next_state))
        }
        GenerationEvent::Finished { reason, usage } => {
            let delta = OpenAiDelta {
                role,
                content: None,
            };
            let next_state = if wants_usage {
                StreamState::Usage(generation::usage_to_openai(&usage))
            } else {
                StreamState::Done
            };
            Some((
                header.choice_chunk(delta, Some(reason.as_str())),
                next_state,
            ))
        }
        GenerationEvent::Failed(error) => {
            let body = serde_json::json!({
                "error": { "message": error.to_string(), "type": "server_error" }
            });
            Some((Event::default().json_data(body), StreamState::Done))
        }
    }
}
