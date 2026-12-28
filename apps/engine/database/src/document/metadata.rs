//! Replacing the metadata of a stored document.

use piramid_core::error::Result;
use piramid_core::metadata::Metadata;
use uuid::Uuid;

use super::read::get;
use crate::collection::limits::{ensure_within_limits, WriteSize};
use crate::collection::Collection;
use crate::storage::record_store::RecordStore;
use crate::storage::wal::WalEntry;

/// Replace the metadata of a document. Returns false when the id is not stored.
pub fn update_metadata(collection: &mut Collection, id: &Uuid, metadata: Metadata) -> Result<bool> {
    collection.ensure_writable()?;
    let Some(mut document) = get(collection, id)? else {
        return Ok(false);
    };
    document.metadata = metadata;
    let bytes = RecordStore::encode_document(&document)?;
    ensure_within_limits(collection, &WriteSize::of_replacement(&bytes))?;

    collection.log(WalEntry::update(&document))?;
    let pointer = collection.record_store.append(&bytes)?;
    collection.offsets.insert(*id, pointer);
    collection.resident.put_metadata(*id, document.metadata);
    collection.track_operation()?;
    Ok(true)
}
