//! Reading stored documents by id or by page.

use piramid_core::error::{Result, ServerError};

use crate::services::api::{ListVectorsQuery, VectorResponse};
use crate::services::convert::{document_to_response, parse_document_id};
use crate::services::VECTOR_NOT_FOUND;
use crate::state::SharedState;

/// One document of an existing collection, by UUID.
pub fn get_vector(state: &SharedState, collection_name: &str, id: &str) -> Result<VectorResponse> {
    state.ensure_available()?;

    let handle = state.get_existing_collection(collection_name)?;
    let id = parse_document_id(id)?;

    let collection = state.read_collection(collection_name, &handle);
    let document = collection
        .get(&id)?
        .ok_or_else(|| ServerError::NotFound(VECTOR_NOT_FOUND.to_string()))?;
    Ok(document_to_response(document))
}

/// One page of the documents of an existing collection, in unspecified order.
pub fn list_vectors(
    state: &SharedState,
    collection_name: &str,
    query: ListVectorsQuery,
) -> Result<Vec<VectorResponse>> {
    state.ensure_available()?;

    let handle = state.get_existing_collection(collection_name)?;
    let collection = state.read_collection(collection_name, &handle);
    let page = collection.page(query.offset, query.limit)?;
    Ok(page.into_iter().map(document_to_response).collect())
}
