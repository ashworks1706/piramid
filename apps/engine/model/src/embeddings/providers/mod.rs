//! The embedding providers this build can construct.

mod factory;
mod http;
pub mod ollama;
pub mod openai;
#[cfg(feature = "inference-candle")]
pub mod piramid;

pub use factory::create_embedder;
pub use ollama::OllamaEmbedder;
pub use openai::OpenAIEmbedder;
