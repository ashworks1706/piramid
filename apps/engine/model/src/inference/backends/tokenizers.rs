//! Tokenizers backed by the tokenizers crate, reading a checkpoint's tokenizer.json.

use std::path::Path;

use piramid_core::error::InferenceError;

use crate::inference::tokenizer::Tokenizer;

/// A tokenizer.json tokenizer.
#[derive(Debug)]
pub struct JsonTokenizer {
    inner: tokenizers::Tokenizer,
}

impl JsonTokenizer {
    /// Read tokenizer.json from the directory at path.
    pub fn load(path: &Path) -> Result<Self, InferenceError> {
        if !path.is_dir() {
            return Err(InferenceError::Load(format!(
                "{}: tokenizer path must be a directory holding tokenizer.json",
                path.display()
            )));
        }
        let file = path.join("tokenizer.json");
        let inner = tokenizers::Tokenizer::from_file(&file)
            .map_err(|error| InferenceError::Load(format!("{}: {error}", file.display())))?;
        Ok(Self { inner })
    }
}

impl Tokenizer for JsonTokenizer {
    fn encode(&self, text: &str) -> Result<Vec<u32>, InferenceError> {
        self.inner
            .encode(text, false)
            .map(|encoding| encoding.get_ids().to_vec())
            .map_err(|error| InferenceError::Runtime(format!("tokenize: {error}")))
    }

    fn encode_with_template(&self, text: &str) -> Result<Vec<u32>, InferenceError> {
        self.inner
            .encode(text, true)
            .map(|encoding| encoding.get_ids().to_vec())
            .map_err(|error| InferenceError::Runtime(format!("tokenize: {error}")))
    }

    fn decode(&self, tokens: &[u32], skip_special: bool) -> Result<String, InferenceError> {
        self.inner
            .decode(tokens, skip_special)
            .map_err(|error| InferenceError::Runtime(format!("detokenize: {error}")))
    }

    fn token_id(&self, token: &str) -> Option<u32> {
        self.inner.token_to_id(token)
    }
}
