//! Generation use cases: building the prompt, retrieving passages, and queuing the run.

// rag in its simple form:
// 1. turn the question into a vector
// 2. find the passages that are close to it
// 3. paste them in front of the prompt
// 4. let the model write
// the model never sees a vector here, it just reads text, like you would.

mod chat_completion;
mod engine;
mod generate;
mod prompt;
mod retrieval;
mod sampling;
mod usage;

pub use chat_completion::{ensure_supported, start_chat_completion, StartedChatCompletion};
pub use engine::{model, INFERENCE_NOT_ENABLED};
pub use generate::{start_generation, StartedGeneration};
pub use prompt::insert_passages;
pub use retrieval::chat_retrieval_query;
pub use sampling::{apply_overrides, Overrides};
pub use usage::{usage_to_openai, usage_to_response};
