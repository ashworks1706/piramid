//! Inserting, upserting and deleting documents.

use std::time::Instant;

use piramid_core::error::Result;
use piramid_core::validation::{self, invalid_request};
use piramid_core::Document;
use uuid::Uuid;

use crate::services::api::{
    DeleteResponse, DeleteVectorsRequest, InsertRequest, InsertResponse, UpsertRequest,
    UpsertResponse,
};
use crate::services::convert::{json_to_metadata, parse_document_id, parse_metadata_list};
use crate::services::duration::latency_ms;
use crate::services::MAX_BATCH_SIZE;
use crate::state::SharedState;

/// Insert documents.
#[tracing::instrument(
    name = "insert",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection_name, inserted = tracing::field::Empty)
)]
pub fn insert_vector(
    state: &SharedState,
    collection_name: &str,
    request: InsertRequest,
) -> Result<InsertResponse> {
    state.ensure_write_allowed()?;
    validation::validate_collection_name(collection_name)?;

    let documents = build_documents(request)?;
    let handle = state.get_or_create_collection(collection_name)?;
    let mut collection = state.write_collection(collection_name, &handle);

    let start = Instant::now();
    let ids = collection.insert_batch(documents)?;
    let duration = start.elapsed();

    if let Some(tracker) = state.collection_manager.tracker(collection_name) {
        tracker.record_insert(duration);
    }
    tracing::Span::current().record("inserted", ids.len());
    Ok(InsertResponse {
        count: ids.len(),
        ids: ids.into_iter().map(|id| id.to_string()).collect(),
        latency_ms: latency_ms(duration),
    })
}

/// Insert a vector, replacing any existing one with the same id.
#[tracing::instrument(
    name = "upsert",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection_name)
)]
pub fn upsert_vector(
    state: &SharedState,
    collection_name: &str,
    request: UpsertRequest,
) -> Result<UpsertResponse> {
    state.ensure_write_allowed()?;
    validation::validate_collection_name(collection_name)?;
    validation::validate_text(&request.text)?;
    validation::validate_vector(&request.vector)?;

    let vector = if request.normalize {
        validation::normalize_vector(&request.vector)?
    } else {
        request.vector
    };
    let metadata = json_to_metadata(request.metadata)?;
    let id = match request.id {
        Some(id) => parse_document_id(&id)?,
        None => Uuid::new_v4(),
    };
    let mut document = Document::with_metadata(vector, request.text, metadata);
    document.id = id;

    let handle = state.get_or_create_collection(collection_name)?;
    let mut collection = state.write_collection(collection_name, &handle);
    // only to tell the caller if it was new or replaced. still under the same lock, so nobody can
    // sneak in between.
    let created = collection.get(&id)?.is_none();

    let start = Instant::now();
    collection.upsert(document)?;
    let duration = start.elapsed();

    if created {
        if let Some(tracker) = state.collection_manager.tracker(collection_name) {
            tracker.record_insert(duration);
        }
    }
    tracing::info!(
        target: "piramid::writes",
        collection = %collection_name,
        id = %id,
        created = created,
        "upsert_request"
    );
    Ok(UpsertResponse {
        id: id.to_string(),
        created,
        latency_ms: latency_ms(duration),
    })
}

/// Delete one document of an existing collection, by UUID.
pub fn delete_vector(
    state: &SharedState,
    collection_name: &str,
    id: &str,
) -> Result<DeleteResponse> {
    state.ensure_write_allowed()?;

    let handle = state.get_existing_collection(collection_name)?;
    let id = parse_document_id(id)?;
    let mut collection = state.write_collection(collection_name, &handle);

    let start = Instant::now();
    let deleted = collection.delete(&id)?;
    let duration = start.elapsed();

    Ok(DeleteResponse {
        deleted_count: usize::from(deleted),
        latency_ms: latency_ms(duration),
    })
}

/// Delete several vectors by id.
#[tracing::instrument(
    name = "delete_vectors",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection_name)
)]
pub fn delete_vectors(
    state: &SharedState,
    collection_name: &str,
    request: DeleteVectorsRequest,
) -> Result<DeleteResponse> {
    state.ensure_write_allowed()?;
    validation::validate_collection_name(collection_name)?;
    validation::validate_batch_size(request.ids.len(), MAX_BATCH_SIZE, "Delete")?;

    let handle = state.get_existing_collection(collection_name)?;
    let ids = request
        .ids
        .iter()
        .map(|id| parse_document_id(id))
        .collect::<Result<Vec<_>>>()?;
    let mut collection = state.write_collection(collection_name, &handle);

    let start = Instant::now();
    let deleted_count = collection.delete_batch(&ids)?;
    let duration = start.elapsed();

    Ok(DeleteResponse {
        deleted_count,
        latency_ms: latency_ms(duration),
    })
}

// the request has three lists next to each other: vectors, texts, metadata. number 3 of one
// belongs to number 3 of the others. if the lengths dont match, we would glue the wrong text to a
// vector and nobody would notice.
// all of this runs before we take the lock.
/// Turn a request into documents, rejecting any length disagreement between its lists.
fn build_documents(request: InsertRequest) -> Result<Vec<Document>> {
    let InsertRequest {
        vectors,
        texts,
        metadata,
        normalize,
    } = request;

    validation::validate_batch_size(vectors.len(), MAX_BATCH_SIZE, "Insert")?;
    if vectors.is_empty() {
        return Err(invalid_request("vectors must not be empty"));
    }
    if vectors.len() != texts.len() {
        return Err(invalid_request(format!(
            "vectors and texts length mismatch: {} vectors, {} texts",
            vectors.len(),
            texts.len()
        )));
    }
    let metadata = parse_metadata_list(metadata, vectors.len(), "vectors")?;
    validation::validate_vectors(&vectors)?;
    for text in &texts {
        validation::validate_text(text)?;
    }

    let vectors = if normalize {
        normalize_vectors(&vectors)?
    } else {
        vectors
    };
    Ok(vectors
        .into_iter()
        .zip(texts)
        .zip(metadata)
        .map(|((vector, text), metadata)| Document::with_metadata(vector, text, metadata))
        .collect())
}

fn normalize_vectors(vectors: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
    vectors
        .iter()
        .enumerate()
        .map(|(index, vector)| {
            validation::normalize_vector(vector)
                .map_err(|error| invalid_request(format!("Vector at index {index}: {error}")))
        })
        .collect()
}
