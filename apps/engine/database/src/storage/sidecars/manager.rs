//! One owner for every sidecar path and format beside the record file of a collection.

use std::collections::HashMap;
use std::fs;

use piramid_core::error::{Result, StorageError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::durable::write_atomic;
use super::offsets::EntryPointer;
use crate::storage::centroids::Centroids;
use crate::storage::codec;
use crate::storage::manifest::CollectionMetadata;

/// Owns the path and serialization for every file beside a collection's base path.
#[derive(Clone, Copy)]
pub struct SidecarManager<'a> {
    base: &'a str,
}

/// Checkpoint bookkeeping persisted beside the WAL.
#[derive(Serialize, Deserialize, Default)]
struct WalMeta {
    last_checkpoint_seq: u64,
}

impl<'a> SidecarManager<'a> {
    /// The sidecars beside the record file at the base path.
    pub fn at(base: &'a str) -> Self {
        Self { base }
    }

    // keep this list complete. deleting a collection goes through it, so a file that is missing
    // here stays on the disk forever.
    /// Every suffix this type appends to a base path, including the index sidecar from Piramid 0.2.
    pub const SUFFIXES: [&'static str; 9] = [
        ".wal.db",
        ".wal.meta",
        ".offsets.db",
        ".manifest.db",
        ".vecindex.db",
        ".ivf.db",
        ".compact",
        ".compact.offsets",
        ".compact.commit",
    ];

    /// Every sidecar path beside this base, existing or not.
    pub fn all_paths(&self) -> Vec<String> {
        Self::SUFFIXES
            .iter()
            .map(|suffix| format!("{}{suffix}", self.base))
            .collect()
    }

    /// Path of the write-ahead log.
    pub fn wal_path(&self) -> String {
        format!("{}.wal.db", self.base)
    }

    /// Path of the WAL checkpoint bookkeeping file.
    pub fn wal_meta_path(&self) -> String {
        format!("{}.wal.meta", self.base)
    }

    /// Path of the offsets sidecar: uuid to a byte range in the record file.
    pub fn offsets_path(&self) -> String {
        format!("{}.offsets.db", self.base)
    }

    /// Path of the manifest sidecar: schema version, name, dimensions, counts.
    pub fn manifest_path(&self) -> String {
        format!("{}.manifest.db", self.base)
    }

    /// Path of the ivf sidecar: the trained centroids of an inverted-file index.
    pub fn ivf_path(&self) -> String {
        format!("{}.ivf.db", self.base)
    }

    /// Path of the record file a compaction rewrites live documents into.
    pub fn compact_path(&self) -> String {
        format!("{}.compact", self.base)
    }

    /// Path of the offsets a compaction writes for the records in [SidecarManager::compact_path].
    pub fn compact_offsets_path(&self) -> String {
        format!("{}.compact.offsets", self.base)
    }

    /// Path of the marker whose presence commits a compaction.
    pub fn compact_commit_path(&self) -> String {
        format!("{}.compact.commit", self.base)
    }

    /// Persist the offset index.
    pub fn save_offsets(&self, offsets: &HashMap<Uuid, EntryPointer>) -> Result<()> {
        Self::write_bincode(&self.offsets_path(), offsets)
    }

    /// Persist the offsets of a compacted record file to [SidecarManager::compact_offsets_path].
    pub fn save_compact_offsets(&self, offsets: &HashMap<Uuid, EntryPointer>) -> Result<()> {
        Self::write_bincode(&self.compact_offsets_path(), offsets)
    }

    /// Load the offset index. A missing sidecar is an empty collection.
    pub fn load_offsets(&self) -> Result<HashMap<Uuid, EntryPointer>> {
        let path = self.offsets_path();
        let Some(data) = Self::read_optional(&path)? else {
            return Ok(HashMap::new());
        };
        codec::decode(&data).map_err(|error| {
            StorageError::CorruptedSidecar(format!("failed to decode {path}: {error}")).into()
        })
    }

    /// Persist the collection manifest.
    pub fn save_manifest(&self, metadata: &CollectionMetadata) -> Result<()> {
        Self::write_bincode(&self.manifest_path(), metadata)
    }

    /// Load the manifest, refusing one written under a different schema version.
    pub fn load_manifest(&self) -> Result<Option<CollectionMetadata>> {
        let path = self.manifest_path();
        let Some(bytes) = Self::read_optional(&path)? else {
            return Ok(None);
        };
        CollectionMetadata::decode(&bytes).map(Some)
    }

    /// Persist the trained centroids.
    pub fn save_centroids(&self, centroids: &Centroids) -> Result<()> {
        Self::write_bincode(&self.ivf_path(), centroids)
    }

    /// Load the trained centroids. A missing sidecar is an index not trained yet.
    pub fn load_centroids(&self) -> Result<Option<Centroids>> {
        let path = self.ivf_path();
        let Some(data) = Self::read_optional(&path)? else {
            return Ok(None);
        };
        codec::decode(&data).map(Some).map_err(|error| {
            StorageError::CorruptedSidecar(format!("failed to decode {path}: {error}")).into()
        })
    }

    /// Record the last checkpointed WAL sequence, atomically via a temp file.
    pub fn save_wal_meta(&self, last_checkpoint_seq: u64) -> Result<()> {
        let meta = WalMeta {
            last_checkpoint_seq,
        };
        write_atomic(&self.wal_meta_path(), &serde_json::to_vec(&meta)?)
    }

    /// Last checkpointed WAL sequence, 0 when no checkpoint has happened.
    pub fn load_wal_meta(&self) -> Result<u64> {
        let Some(data) = Self::read_optional(&self.wal_meta_path())? else {
            return Ok(0);
        };
        let meta: WalMeta = serde_json::from_slice(&data)?;
        Ok(meta.last_checkpoint_seq)
    }

    /// Serializes a value with bincode and writes it to a path atomically.
    fn write_bincode<T: Serialize>(path: &str, value: &T) -> Result<()> {
        write_atomic(path, &codec::encode(value)?)
    }

    /// Reads a path, returning None when the file is missing.
    fn read_optional(path: &str) -> Result<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(data) => Ok(Some(data)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}
