//! Opening a collection: settle an interrupted compaction, load sidecars, replay the WAL.

use std::collections::HashMap;
use std::path::Path;

use piramid_core::config::CollectionConfig;
use piramid_core::error::{Result, StorageError};
use piramid_core::Document;
use uuid::Uuid;

use super::checkpoint::{checkpoint, CheckpointManager};
use super::{compact, Collection};
use crate::document::{delete_unlogged, insert_unlogged};
use crate::resident::ResidentManager;
use crate::storage::manifest::CollectionMetadata;
use crate::storage::record_store::RecordStore;
use crate::storage::sidecars::EntryPointer;
use crate::storage::wal::{Wal, WalEntry};
use crate::storage::SidecarManager;

/// Settings a collection is opened with.
#[derive(Clone, Default)]
pub struct CollectionOpenOptions {
    /// Configuration the collection runs with.
    pub config: CollectionConfig,
}

impl From<CollectionConfig> for CollectionOpenOptions {
    fn from(config: CollectionConfig) -> Self {
        Self { config }
    }
}

// opening is also the repair. we never know how it ended last time, so always the same order:
// 1. half finished compaction? finish it or throw it away
// 2. read where the documents are
// 3. load the vectors into memory
// 4. read the diary (wal) and do again what isnt saved yet
// 5. checkpoint, so we dont have to do it a second time
/// Opens the collection at path, finishing an interrupted compaction and replaying the WAL.
pub fn open(path: &str, options: CollectionOpenOptions) -> Result<Collection> {
    let config = options.config;
    let name = name_from_path(path)?;
    let sidecars = SidecarManager::at(path);

    let stored_manifest = sidecars.load_manifest()?;
    compact::recover(path)?;
    let offsets = sidecars.load_offsets()?;

    let is_new = stored_manifest.is_none();
    let manifest = match stored_manifest {
        Some(mut manifest) => {
            manifest.update_vector_count(offsets.len())?;
            manifest
        }
        None => new_manifest(name, &config, &offsets)?,
    };
    let record_store = RecordStore::open(path, &config, &offsets)?;
    if is_new {
        sidecars.save_manifest(&manifest)?;
    }

    let (wal, unsaved_entries) = open_wal(&sidecars, &config)?;
    let mut collection = Collection {
        record_store,
        offsets,
        resident: ResidentManager::new(),
        config,
        manifest,
        path: path.to_string(),
        checkpoint: CheckpointManager::new(wal)?,
        unfinished_compaction: None,
    };
    collection.load_resident()?;

    // The WAL is cleared only once the checkpoint has made the replayed state durable.
    if !unsaved_entries.is_empty() {
        replay(&mut collection, unsaved_entries)?;
        checkpoint(&mut collection)?;
    }
    Ok(collection)
}

/// The collection name: the file stem of its path. A path without one is an error.
fn name_from_path(path: &str) -> Result<String> {
    let stem = Path::new(path).file_stem().and_then(|stem| stem.to_str());
    match stem {
        Some(name) => Ok(name.to_string()),
        None => Err(StorageError::InvalidPath(format!(
            "collection path '{path}' has no usable file stem to name the collection"
        ))
        .into()),
    }
}

// documents but no manifest = something is really wrong. we could guess the metric, but a wrong
// guess gives wrong results forever. so stop here.
/// The manifest of a collection that has none yet. Stored documents without one are an error.
fn new_manifest(
    name: String,
    config: &CollectionConfig,
    offsets: &HashMap<Uuid, EntryPointer>,
) -> Result<CollectionMetadata> {
    if !offsets.is_empty() {
        return Err(StorageError::CorruptedData(format!(
            "collection '{name}' has {} documents but no manifest",
            offsets.len()
        ))
        .into());
    }
    CollectionMetadata::new(name, config.search.metric)
}

/// The log, ready for the next write, and its entries that no checkpoint has saved yet.
fn open_wal(
    sidecars: &SidecarManager<'_>,
    config: &CollectionConfig,
) -> Result<(Wal, Vec<WalEntry>)> {
    let path = sidecars.wal_path().into();
    if !config.wal.enabled {
        return Ok((Wal::disabled(path, 1), Vec::new()));
    }
    let saved_seq = sidecars.load_wal_meta()?;
    let wal = Wal::new(path, saved_seq + 1, config.wal.sync_on_write)?;
    let unsaved_entries = wal.replay(saved_seq)?;
    Ok((wal, unsaved_entries))
}

/// Do every logged operation again, in order, without logging it a second time.
fn replay(collection: &mut Collection, entries: Vec<WalEntry>) -> Result<()> {
    for entry in entries {
        match entry {
            WalEntry::Insert {
                id,
                vector,
                text,
                metadata,
                ..
            } => {
                let document = Document {
                    id,
                    vector,
                    text,
                    metadata,
                };
                insert_unlogged(collection, document)?;
            }
            // An update replays as a delete followed by an insert.
            WalEntry::Update {
                id,
                vector,
                text,
                metadata,
                ..
            } => {
                let document = Document {
                    id,
                    vector,
                    text,
                    metadata,
                };
                delete_unlogged(collection, &id)?;
                insert_unlogged(collection, document)?;
            }
            WalEntry::Delete { id, .. } => delete_unlogged(collection, &id)?,
            WalEntry::Checkpoint { .. } => {}
        }
    }
    Ok(())
}
