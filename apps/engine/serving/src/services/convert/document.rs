//! Documents, hits and the names a request points at them with.

use piramid_core::error::Result;
use piramid_core::validation::invalid_request;
use piramid_core::{Document, Hit};
use piramid_hardware::compute::{ComputeError, Metric};
use uuid::Uuid;

use super::metadata_to_json;
use crate::services::api::{HitResponse, VectorResponse};

/// Reads the document id a request gives.
pub fn parse_document_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| invalid_request(format!("Invalid UUID: {id}")))
}

/// Resolve a requested metric name against the collection's; absent means the collection's metric.
pub fn parse_metric(requested: Option<String>, collection_metric: Metric) -> Result<Metric> {
    let Some(name) = requested else {
        return Ok(collection_metric);
    };
    name.parse()
        .map_err(|error: ComputeError| invalid_request(error.to_string()))
}

/// Convert a stored document to its wire shape.
pub fn document_to_response(document: Document) -> VectorResponse {
    VectorResponse {
        id: document.id.to_string(),
        vector: document.vector().to_vec(),
        text: document.text,
        metadata: metadata_to_json(&document.metadata),
    }
}

/// Convert a search hit to its wire shape.
pub fn hit_to_response(hit: Hit) -> HitResponse {
    HitResponse {
        id: hit.document.id.to_string(),
        score: hit.score,
        text: hit.document.text,
        metadata: metadata_to_json(&hit.document.metadata),
    }
}
