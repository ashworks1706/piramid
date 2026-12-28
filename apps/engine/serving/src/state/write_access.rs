//! Refusing writes while the disk is almost full.

use std::sync::atomic::Ordering;

use piramid_core::error::{Result, ServerError};

use super::app_state::DISK_SPACE_UNKNOWN;
use super::AppState;

impl AppState {
    // a full disk is the worst thing for a database, because then it cant even clean up. so stop
    // writing while there is still some room. reading still works, and so does deleting a whole
    // collection.
    /// Error with 503 when shutting down or below the free-space floor.
    pub fn ensure_write_allowed(&self) -> Result<()> {
        self.ensure_available()?;
        let Some(min_free_bytes) = self.disk_min_free_bytes() else {
            return Ok(());
        };
        let free_bytes = crate::disk::free_bytes(&self.data_dir)?
            .ok_or_else(|| ServerError::Internal(DISK_SPACE_UNKNOWN.into()))?;

        if free_bytes >= min_free_bytes {
            self.restore_write_access(free_bytes, min_free_bytes);
            return Ok(());
        }
        Err(self.low_disk_error(free_bytes, min_free_bytes).into())
    }

    /// Leaves read-only mode, logging it when the server was in it.
    fn restore_write_access(&self, free_bytes: u64, min_free_bytes: u64) {
        // swap gives back the old value. so this logs only once, when it changes, and not at
        // every write.
        let was_read_only = self.read_only.swap(false, Ordering::Relaxed);
        if was_read_only {
            tracing::info!(
                target: "piramid::disk",
                free_bytes = free_bytes,
                min_free = min_free_bytes,
                "write_access_restored"
            );
        }
    }

    /// The error a write gets on a low disk, entering read-only mode when that is configured.
    fn low_disk_error(&self, free_bytes: u64, min_free_bytes: u64) -> ServerError {
        if self.disk_readonly_on_low_space() {
            self.read_only.store(true, Ordering::Relaxed);
            return ServerError::ServiceUnavailable(
                "Low disk space; write operations disabled".into(),
            );
        }
        tracing::warn!(
            target: "piramid::disk",
            free_bytes = free_bytes,
            min_free = min_free_bytes,
            "disk_space_low"
        );
        ServerError::ServiceUnavailable(format!(
            "free disk space {free_bytes} bytes is below startup.disk.min_free_bytes \
             {min_free_bytes}"
        ))
    }
}
