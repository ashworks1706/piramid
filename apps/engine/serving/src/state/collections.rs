//! Opening and locking collections on behalf of a request.

use std::time::Instant;

use parking_lot::{RwLockReadGuard, RwLockWriteGuard};
use piramid_core::error::{PiramidError, Result};
use piramid_core::stats::{record_lock_read, record_lock_write};
use piramid_database::{Collection, CollectionHandle};

use super::AppState;

impl AppState {
    /// Handle to a collection that is loaded or present on disk, opening it if needed.
    pub fn get_existing_collection(&self, name: &str) -> Result<CollectionHandle> {
        self.ensure_available()?;
        self.collection_manager.get_existing(name)
    }

    /// Handle to a collection, opening or creating it if needed.
    pub fn get_or_create_collection(&self, name: &str) -> Result<CollectionHandle> {
        self.ensure_available()?;
        self.collection_manager.get_or_create(name)
    }

    // a query can be slow for two reasons: the search itself, or somebody else had the lock and we
    // stood in line. from outside both look the same, so we write down the waiting. every service
    // locks through these two, so nobody can forget it.
    /// Locks a collection for reading and records how long the lock took to get.
    pub fn read_collection<'a>(
        &self,
        name: &str,
        handle: &'a CollectionHandle,
    ) -> RwLockReadGuard<'a, Collection> {
        let lock_start = Instant::now();
        let collection = handle.read();
        record_lock_read(self.collection_manager.tracker(name).as_deref(), lock_start);
        collection
    }

    /// Locks a collection for writing and records how long the lock took to get.
    pub fn write_collection<'a>(
        &self,
        name: &str,
        handle: &'a CollectionHandle,
    ) -> RwLockWriteGuard<'a, Collection> {
        let lock_start = Instant::now();
        let collection = handle.write();
        record_lock_write(self.collection_manager.tracker(name).as_deref(), lock_start);
        collection
    }

    /// Checkpoints and flushes every loaded collection, returning each failure's name and error.
    pub fn checkpoint_all(&self) -> Vec<(String, PiramidError)> {
        let mut failures = Vec::new();
        for (name, handle) in self.collection_manager.loaded_collections() {
            let mut collection = handle.write();
            if let Err(error) = collection.checkpoint().and_then(|()| collection.flush()) {
                failures.push((name, error));
            }
        }
        failures
    }
}
