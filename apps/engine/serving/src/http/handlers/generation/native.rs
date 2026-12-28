//! /api/model and /api/generate.

use axum::extract::State;
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::stream::{self, Stream, StreamExt};
use piramid_model::inference::batching::GenerationEvent;
use piramid_model::inference::Generation;
use serde::Serialize;

use super::sse::{sse_response, SseItem};
use crate::http::ApiResult;
use crate::services::api::{
    DoneEventDto, GenerateRequest, GenerateResponse, ModelResponse, TokenEventDto,
};
use crate::services::generation;
use crate::state::SharedState;

/// GET /api/model: the loaded model.
pub async fn model(State(state): State<SharedState>) -> ApiResult<Json<ModelResponse>> {
    Ok(Json(generation::model(&state)?))
}

/// POST /api/generate: generate from a prompt or conversation, as JSON or server-sent events.
pub async fn generate(
    State(state): State<SharedState>,
    Json(request): Json<GenerateRequest>,
) -> ApiResult<Response> {
    let wants_stream = request.stream;
    let started = generation::start_generation(&state, request).await?;

    if wants_stream {
        let retrieval_event = started
            .retrieval
            .map(|retrieved| json_event("retrieval", &retrieved));
        let events = stream::iter(retrieval_event).chain(generation_events(started.generation));
        return Ok(sse_response(events));
    }

    let completion = started.generation.collect().await?;
    Ok(Json(GenerateResponse {
        text: completion.text,
        finish_reason: completion.reason.as_str(),
        usage: generation::usage_to_response(&completion.usage),
        retrieval: started.retrieval,
    })
    .into_response())
}

/// One token event per token, then done or error, after which the stream ends.
fn generation_events(generation: Generation) -> impl Stream<Item = SseItem> {
    stream::unfold(Some(generation), |running| async move {
        let mut generation = running?;
        let event = generation.next().await?;
        let is_last = !matches!(event, GenerationEvent::Token { .. });
        Some((to_sse(event), (!is_last).then_some(generation)))
    })
}

fn to_sse(event: GenerationEvent) -> SseItem {
    match event {
        GenerationEvent::Token { token, text } => {
            json_event("token", &TokenEventDto { token, text })
        }
        GenerationEvent::Finished { reason, usage } => json_event(
            "done",
            &DoneEventDto {
                finish_reason: reason.as_str(),
                usage: generation::usage_to_response(&usage),
            },
        ),
        GenerationEvent::Failed(error) => {
            json_event("error", &serde_json::json!({ "error": error.to_string() }))
        }
    }
}

fn json_event<T: Serialize>(name: &str, body: &T) -> SseItem {
    Event::default().event(name).json_data(body)
}
