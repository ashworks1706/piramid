//! Text to tokens and back: the [Tokenizer] contract, chat template, and streamed decoding.

// the model doesnt know letters, only numbers. "unbelievable" -> maybe [un, believ, able] ->
// [359, 88123, 481]. (the numbers here are made up.)

pub mod chat;
pub mod stream;

use piramid_core::error::InferenceError;

pub use chat::{ChatMessage, ChatTemplate};
pub use stream::TextStream;

/// Converts between text and the token ids of one model.
pub trait Tokenizer: Send + Sync {
    /// Token ids of text. Special tokens written in the text are recognised as special tokens.
    fn encode(&self, text: &str) -> Result<Vec<u32>, InferenceError>;

    // why two encodes? some tokenizers add special tokens at the start or end on their own. in a
    // chat the template already wrote them, so doing it again would double them. for embeddings
    // there is no template, so there we want it.
    /// Token ids of text with the tokenizer's own post-processing applied.
    fn encode_with_template(&self, text: &str) -> Result<Vec<u32>, InferenceError>;

    /// Text of token ids, with special tokens left out when skip_special is set.
    fn decode(&self, tokens: &[u32], skip_special: bool) -> Result<String, InferenceError>;

    /// The id of a token written exactly as the vocabulary holds it.
    fn token_id(&self, token: &str) -> Option<u32>;
}
