//! The operations a write-ahead log records.

use std::collections::HashMap;

use piramid_core::metadata::MetadataValue;
use piramid_core::Document;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// the entry has everything inside (vector, text, metadata), not just "document 5 changed". after
// a crash the data file might not have it, so this line has to be enough to do it again.
/// One logged operation, replayed in sequence order when a collection opens.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum WalEntry {
    /// A new document.
    Insert {
        /// Document id.
        id: Uuid,
        /// Document vector.
        vector: Vec<f32>,
        /// Document text.
        text: String,
        /// Document metadata.
        metadata: HashMap<String, MetadataValue>,
        /// Sequence number assigned when the entry was logged.
        seq: u64,
    },
    /// A replacement of an existing document, replayed as a delete then an insert.
    Update {
        /// Id of the document replaced.
        id: Uuid,
        /// Replacement vector.
        vector: Vec<f32>,
        /// Replacement text.
        text: String,
        /// Replacement metadata.
        metadata: HashMap<String, MetadataValue>,
        /// Sequence number assigned when the entry was logged.
        seq: u64,
    },
    /// A removal of a document.
    Delete {
        /// Id of the document removed.
        id: Uuid,
        /// Sequence number assigned when the entry was logged.
        seq: u64,
    },
    /// A marker that sidecars were saved.
    Checkpoint {
        /// Time of the checkpoint in Unix seconds.
        timestamp: u64,
        /// Sequence number assigned when the entry was logged.
        seq: u64,
    },
}

// the constructors all start with seq 0. the real number comes from the log, when the entry is
// written.
impl WalEntry {
    /// An entry for storing a new document.
    pub fn insert(document: &Document) -> Self {
        WalEntry::Insert {
            id: document.id,
            vector: document.vector().to_vec(),
            text: document.text.clone(),
            metadata: document.metadata.clone(),
            seq: 0,
        }
    }

    /// An entry for replacing the stored document of the same id.
    pub fn update(document: &Document) -> Self {
        WalEntry::Update {
            id: document.id,
            vector: document.vector().to_vec(),
            text: document.text.clone(),
            metadata: document.metadata.clone(),
            seq: 0,
        }
    }

    /// An entry for removing a document.
    pub fn delete(id: Uuid) -> Self {
        WalEntry::Delete { id, seq: 0 }
    }

    /// An entry for a checkpoint taken at timestamp, in Unix seconds.
    pub fn checkpoint(timestamp: u64) -> Self {
        WalEntry::Checkpoint { timestamp, seq: 0 }
    }

    /// The sequence number of the entry.
    pub fn seq(&self) -> u64 {
        match self {
            WalEntry::Insert { seq, .. }
            | WalEntry::Update { seq, .. }
            | WalEntry::Delete { seq, .. }
            | WalEntry::Checkpoint { seq, .. } => *seq,
        }
    }

    /// Give the entry its place in the log.
    pub fn set_seq(&mut self, next_seq: u64) {
        match self {
            WalEntry::Insert { seq, .. }
            | WalEntry::Update { seq, .. }
            | WalEntry::Delete { seq, .. }
            | WalEntry::Checkpoint { seq, .. } => *seq = next_seq,
        }
    }
}
