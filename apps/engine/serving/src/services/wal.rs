//! The state of the write-ahead log of one collection.

use std::io::ErrorKind;

use piramid_core::error::Result;
use piramid_database::storage::SidecarManager;
use piramid_database::Collection;

/// How far a collection is behind its last checkpoint.
pub(super) struct WalStatus {
    /// Time of the last checkpoint, in seconds since the Unix epoch.
    pub(super) last_checkpoint: Option<u64>,
    /// Seconds since the last checkpoint.
    pub(super) checkpoint_age_secs: Option<u64>,
    /// Size of the log file. None when the file does not exist.
    pub(super) wal_size_bytes: Option<u64>,
}

/// Reads the state of the write-ahead log of a collection.
pub(super) fn wal_status(collection: &Collection) -> Result<WalStatus> {
    let last_checkpoint = collection.checkpoint.last_checkpoint();
    let checkpoint_age_secs = match last_checkpoint {
        Some(timestamp) => piramid_core::clock::unix_secs()?.checked_sub(timestamp),
        None => None,
    };
    let wal_path = SidecarManager::at(&collection.path).wal_path();
    Ok(WalStatus {
        last_checkpoint,
        checkpoint_age_secs,
        wal_size_bytes: file_size_bytes(&wal_path)?,
    })
}

// no file is fine, just nothing written yet. but "no permission" is a real problem, so that one
// stays an error.
/// Size of a file, or None when there is no such file.
fn file_size_bytes(path: &str) -> Result<Option<u64>> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.len())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
