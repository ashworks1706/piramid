//! Vector, range and text search request and response shapes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A metadata predicate: field name, then operator, then value.
pub type FilterRequest = HashMap<String, HashMap<String, Value>>;

/// Number of hits a search returns when the request omits k.
pub fn default_k() -> usize {
    10
}

/// Search a collection with one or more query vectors.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    /// Query vectors, searched as one batch. Must not be empty.
    pub vectors: Vec<Vec<f32>>,
    /// Maximum number of hits per query. 10 when omitted.
    #[serde(default = "default_k")]
    pub k: usize,
    /// Similarity metric: cosine, euclidean or dot. The metric of the collection when omitted.
    #[serde(default)]
    pub metric: Option<String>,
    /// Metadata predicate, mapping a field name to an operator and value.
    #[serde(default)]
    pub filter: Option<FilterRequest>,
    /// Partitions of an ivf index to score. The configured nprobe when omitted; refused on a
    /// collection with an exact index.
    #[serde(default)]
    pub nprobe: Option<usize>,
}

/// Search a collection for every document scoring at least min_score, up to k per query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeSearchRequest {
    /// Query vectors, searched as one batch. Must not be empty.
    pub vectors: Vec<Vec<f32>>,
    /// Lowest score a hit may have.
    pub min_score: f32,
    /// Maximum number of hits per query. 10 when omitted.
    #[serde(default = "default_k")]
    pub k: usize,
    /// Similarity metric: cosine, euclidean or dot. The metric of the collection when omitted.
    #[serde(default)]
    pub metric: Option<String>,
    /// Metadata predicate, mapping a field name to an operator and value.
    #[serde(default)]
    pub filter: Option<FilterRequest>,
    /// Partitions of an ivf index to score. The configured nprobe when omitted; refused on a
    /// collection with an exact index.
    #[serde(default)]
    pub nprobe: Option<usize>,
}

/// Embed the query text and search with the resulting vector.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextSearchRequest {
    /// Text to embed as the query.
    pub query: String,
    /// Maximum number of hits returned. 10 when omitted.
    #[serde(default = "default_k")]
    pub k: usize,
    /// Similarity metric: cosine, euclidean or dot. The metric of the collection when omitted.
    #[serde(default)]
    pub metric: Option<String>,
    /// Metadata predicate, mapping a field name to an operator and value.
    #[serde(default)]
    pub filter: Option<FilterRequest>,
    /// Partitions of an ivf index to score. The configured nprobe when omitted; refused on a
    /// collection with an exact index.
    #[serde(default)]
    pub nprobe: Option<usize>,
}

/// One search hit.
#[derive(Serialize)]
pub struct HitResponse {
    /// Id of the matched document.
    pub id: String,
    /// Similarity to the query under the requested metric; higher is closer.
    pub score: f32,
    /// Text stored with the document.
    pub text: String,
    /// Metadata stored with the document.
    pub metadata: HashMap<String, Value>,
}

/// One result list per query vector, in request order.
#[derive(Serialize)]
pub struct SearchResponse {
    /// Hits for each query, highest score first.
    pub results: Vec<Vec<HitResponse>>,
    /// Duration of the search itself, excluding embedding and lock wait, in whole milliseconds.
    pub latency_ms: f32,
}
