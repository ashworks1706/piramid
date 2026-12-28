//! Embed request and response shapes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Embed one or more texts and store them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbedRequest {
    /// Texts to embed, one document per text. Must not be empty.
    pub texts: Vec<String>,
    /// One map per text; empty means no metadata, otherwise must match the text list length.
    #[serde(default)]
    pub metadata: Vec<HashMap<String, serde_json::Value>>,
}

/// Documents stored from embedded texts.
#[derive(Serialize)]
pub struct EmbedResponse {
    /// Ids of the stored documents, in request order.
    pub ids: Vec<String>,
    /// Embedding of each text, in request order.
    pub embeddings: Vec<Vec<f32>>,
    /// Tokens consumed across all texts; null if any text went uncounted.
    pub total_tokens: Option<u32>,
}
