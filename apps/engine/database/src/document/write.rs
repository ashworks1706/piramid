//! Writing documents: insert, replace, delete, one at a time or as a batch.

// every write goes the same way:
// 1. check everything, touch nothing
// 2. write it in the wal
// 3. write it to the data file
// 4. update offsets, manifest and memory
// 5. maybe a checkpoint
//
// the checks come first because after step 2 there is no way back. what is in the wal will be
// replayed.

use std::collections::HashSet;

use piramid_core::error::Result;
use piramid_core::validation::{invalid_request, validate_dimensions};
use piramid_core::Document;
use uuid::Uuid;

use super::read::get;
use crate::collection::limits::{ensure_within_limits, WriteSize};
use crate::collection::Collection;
use crate::scorer::validate_scorable;
use crate::storage::record_store::RecordStore;
use crate::storage::sidecars::EntryPointer;
use crate::storage::wal::WalEntry;

/// Store a new document. An id already stored is an error.
pub fn insert(collection: &mut Collection, document: Document) -> Result<Uuid> {
    collection.ensure_writable()?;
    ensure_new_id(collection, &document.id)?;
    validate_scorable(collection.metric(), document.vector())?;
    let bytes = encode_checked(collection, &document)?;
    ensure_within_limits(collection, &WriteSize::of_new(&bytes))?;

    collection.log(WalEntry::insert(&document))?;
    let id = store_encoded(collection, document, &bytes)?;
    collection.track_operation()?;
    Ok(id)
}

// all or nothing: check the whole batch before writing the first one. otherwise document 57 is
// wrong and you have 56 of them stored and no idea which.
/// Store new documents, all of them or none when one is refused.
pub fn insert_batch(collection: &mut Collection, documents: Vec<Document>) -> Result<Vec<Uuid>> {
    collection.ensure_writable()?;
    let Some(first) = documents.first() else {
        return Ok(Vec::new());
    };
    let dimensions = collection
        .manifest
        .dimensions
        .unwrap_or(first.vector().len());
    let encoded = encode_batch(collection, &documents, dimensions)?;
    let batch_bytes = encoded.iter().map(|(_, bytes)| bytes.as_slice());
    ensure_within_limits(collection, &WriteSize::of_batch(batch_bytes))?;

    for document in &documents {
        collection.log(WalEntry::insert(document))?;
    }

    let pointers = collection.record_store.append_batch(&encoded)?;
    let ids = encoded.into_iter().map(|(id, _)| id).collect();
    collection.manifest.set_dimensions(dimensions)?;
    for (document, pointer) in documents.into_iter().zip(pointers) {
        make_resident(collection, document, pointer)?;
    }
    finish_insert(collection)?;
    collection.track_operation()?;
    Ok(ids)
}

/// Store a document, replacing the one with the same id if there is one.
pub fn upsert(collection: &mut Collection, document: Document) -> Result<Uuid> {
    collection.ensure_writable()?;
    let id = document.id;
    if !collection.offsets.contains_key(&id) {
        return insert(collection, document);
    }
    validate_scorable(collection.metric(), document.vector())?;
    let bytes = encode_checked(collection, &document)?;
    ensure_within_limits(collection, &WriteSize::of_replacement(&bytes))?;

    collection.log(WalEntry::update(&document))?;
    delete_unlogged(collection, &id)?;
    store_encoded(collection, document, &bytes)?;
    collection.track_operation()?;
    Ok(id)
}

/// Replace the vector of a document. Returns false when the id is not stored.
pub fn update_vector(collection: &mut Collection, id: &Uuid, vector: Vec<f32>) -> Result<bool> {
    let Some(mut document) = get(collection, id)? else {
        return Ok(false);
    };
    document.vector = vector;
    upsert(collection, document)?;
    Ok(true)
}

/// Remove a document. Returns false when the id is not stored.
pub fn delete(collection: &mut Collection, id: &Uuid) -> Result<bool> {
    collection.ensure_writable()?;
    if !collection.offsets.contains_key(id) {
        return Ok(false);
    }
    collection.log(WalEntry::delete(*id))?;
    delete_unlogged(collection, id)?;
    collection.track_operation()?;
    Ok(true)
}

/// Remove documents and return how many were stored.
pub fn delete_batch(collection: &mut Collection, ids: &[Uuid]) -> Result<usize> {
    collection.ensure_writable()?;

    for id in ids {
        if collection.offsets.contains_key(id) {
            collection.log(WalEntry::delete(*id))?;
        }
    }

    let mut deleted_count = 0;
    for id in ids {
        if collection.offsets.contains_key(id) {
            delete_unlogged(collection, id)?;
            deleted_count += 1;
        }
    }

    if deleted_count > 0 {
        collection.track_operation()?;
    }
    Ok(deleted_count)
}

// the two "unlogged" ones are for the replay after a crash. the wal already has these lines, so
// writing them a second time would be wrong.
/// Check and store one document without logging it.
pub fn insert_unlogged(collection: &mut Collection, document: Document) -> Result<Uuid> {
    let is_new = !collection.offsets.contains_key(&document.id);
    let bytes = encode_checked(collection, &document)?;
    let size = if is_new {
        WriteSize::of_new(&bytes)
    } else {
        WriteSize::of_replacement(&bytes)
    };
    ensure_within_limits(collection, &size)?;
    store_encoded(collection, document, &bytes)
}

// nothing is deleted from the file. we only forget where it is.
/// Forget one document without logging it.
pub fn delete_unlogged(collection: &mut Collection, id: &Uuid) -> Result<()> {
    collection.offsets.remove(id);
    collection.resident.remove(id);
    collection
        .manifest
        .update_vector_count(collection.offsets.len())
}

/// Refuse an id already stored.
fn ensure_new_id(collection: &Collection, id: &Uuid) -> Result<()> {
    if collection.offsets.contains_key(id) {
        return Err(invalid_request(format!(
            "document {id} already exists; use upsert"
        )));
    }
    Ok(())
}

/// The bytes a document is stored as, once its vector has the width the collection holds.
fn encode_checked(collection: &Collection, document: &Document) -> Result<Vec<u8>> {
    if let Some(expected) = collection.manifest.dimensions {
        validate_dimensions(document.vector(), expected)?;
    }
    RecordStore::encode_document(document)
}

/// Check every document of a batch and return the bytes each is stored as.
fn encode_batch(
    collection: &Collection,
    documents: &[Document],
    dimensions: usize,
) -> Result<Vec<(Uuid, Vec<u8>)>> {
    let mut encoded = Vec::with_capacity(documents.len());
    let mut seen_ids = HashSet::with_capacity(documents.len());
    for document in documents {
        ensure_new_id(collection, &document.id)?;
        if !seen_ids.insert(document.id) {
            return Err(invalid_request(format!(
                "document {} appears more than once in the batch",
                document.id
            )));
        }
        validate_dimensions(document.vector(), dimensions)?;
        validate_scorable(collection.metric(), document.vector())?;
        encoded.push((document.id, RecordStore::encode_document(document)?));
    }
    Ok(encoded)
}

/// Write a checked and encoded document to the data file and make it resident.
fn store_encoded(collection: &mut Collection, document: Document, bytes: &[u8]) -> Result<Uuid> {
    let id = document.id;
    let pointer = collection.record_store.append(bytes)?;
    collection
        .manifest
        .set_dimensions(document.vector().len())?;
    make_resident(collection, document, pointer)?;
    finish_insert(collection)?;
    Ok(id)
}

/// Remember where a document is on disk and keep its vector and metadata in memory.
fn make_resident(
    collection: &mut Collection,
    document: Document,
    pointer: EntryPointer,
) -> Result<()> {
    collection.offsets.insert(document.id, pointer);
    collection
        .resident
        .put_vector(document.id, document.vector())?;
    collection
        .resident
        .put_metadata(document.id, document.metadata);
    Ok(())
}

/// Record the new document count, and train the ivf partitions when they are due.
fn finish_insert(collection: &mut Collection) -> Result<()> {
    collection
        .manifest
        .update_vector_count(collection.offsets.len())?;
    collection.train_ivf_if_due()
}
