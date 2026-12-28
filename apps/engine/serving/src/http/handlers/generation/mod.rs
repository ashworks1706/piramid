//! Generation endpoints: /api/generate, /api/model, and OpenAI-compatible /v1 routes.

// two ways to answer: wait and send everything at once, or send every piece when its ready. the
// second one is sse: the connection just stays open and we keep writing lines into it.

mod native;
mod openai;
mod sse;

pub use native::{generate, model};
pub use openai::{openai_chat_completions, openai_models};
