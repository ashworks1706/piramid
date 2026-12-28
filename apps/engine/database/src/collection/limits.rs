//! The configured limits of a collection, checked before anything is written.

use piramid_core::error::Result;
use piramid_core::validation::invalid_request;

use super::Collection;

/// What a write is about to add to a collection.
pub(crate) struct WriteSize {
    /// Documents that are not stored yet. A replaced document does not count.
    pub new_documents: usize,
    /// Encoded bytes of all documents together.
    pub total_bytes: u64,
    /// Encoded bytes of the largest one.
    pub largest_bytes: usize,
}

impl WriteSize {
    /// The size of a new document encoded in bytes.
    pub fn of_new(bytes: &[u8]) -> Self {
        Self {
            new_documents: 1,
            ..Self::of_replacement(bytes)
        }
    }

    // replacing a document doesnt make it one more, so the count stays. the bytes still matter,
    // because the new version is written at the end and the old one stays until compaction.
    /// The size of a document, encoded in bytes, that replaces a stored one.
    pub fn of_replacement(bytes: &[u8]) -> Self {
        Self {
            new_documents: 0,
            total_bytes: bytes.len() as u64,
            largest_bytes: bytes.len(),
        }
    }

    /// The size of a batch of new documents, given the encoded bytes of each.
    pub fn of_batch<'a>(batch: impl ExactSizeIterator<Item = &'a [u8]>) -> Self {
        let mut size = Self {
            new_documents: batch.len(),
            total_bytes: 0,
            largest_bytes: 0,
        };
        for bytes in batch {
            size.total_bytes += bytes.len() as u64;
            size.largest_bytes = size.largest_bytes.max(bytes.len());
        }
        size
    }
}

/// Refuse a write that would take the collection past one of its limits.
pub(crate) fn ensure_within_limits(collection: &Collection, write: &WriteSize) -> Result<()> {
    let limits = collection.config.limits;

    if let Some(max_vectors) = limits.max_vectors {
        let count = collection.count().saturating_add(write.new_documents);
        if write.new_documents > 0 && count > max_vectors {
            return Err(invalid_request("Collection max vectors reached"));
        }
    }

    if let Some(max_bytes) = limits.max_bytes {
        let used_bytes = collection.record_store.used_bytes();
        if used_bytes.saturating_add(write.total_bytes) > max_bytes {
            return Err(invalid_request("Collection max size reached"));
        }
    }

    if let Some(max_vector_bytes) = limits.max_vector_bytes {
        if write.largest_bytes > max_vector_bytes {
            return Err(invalid_request("Vector exceeds max allowed size"));
        }
    }

    Ok(())
}
