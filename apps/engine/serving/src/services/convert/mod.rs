//! Conversions between the HTTP request/response shapes and domain types.

// json from outside -> our types, and back. everything strange gets stopped here, so the code
// further in can trust its input.

mod document;
mod filter;
mod metadata;
mod metrics;

pub use document::{document_to_response, hit_to_response, parse_document_id, parse_metric};
pub use filter::parse_filter;
pub use metadata::{json_to_metadata, metadata_to_json, parse_metadata_list};
pub use metrics::{
    embedding_metrics_to_response, gpu_budget_to_response, gpu_to_response, host_to_response,
    inference_to_response,
};
