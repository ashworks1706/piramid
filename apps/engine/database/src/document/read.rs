//! Reading a stored document.

use piramid_core::error::Result;
use piramid_core::Document;
use uuid::Uuid;

use crate::collection::Collection;

/// The document with id, read from the data file. None when the id is not stored.
pub fn get(collection: &Collection, id: &Uuid) -> Result<Option<Document>> {
    let Some(pointer) = collection.offsets.get(id) else {
        return Ok(None);
    };
    collection.record_store.read_document(pointer).map(Some)
}
