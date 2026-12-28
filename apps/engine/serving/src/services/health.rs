//! Liveness and readiness of the server.

use piramid_core::error::Result;
use piramid_database::Collection;

use super::wal::wal_status;
use crate::services::api::{CollectionHealth, HealthResponse, ReadyzResponse};
use crate::state::SharedState;

/// Liveness of the process and the binary version.
pub fn health() -> HealthResponse {
    HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    }
}

/// Whether an embedding provider is configured.
pub fn embeddings_available(state: &SharedState) -> bool {
    state.embeddings.is_configured()
}

// health = "am i alive?", ready = "can i work?". a server that is shutting down is still alive
// but not ready.
/// Readiness report covering loaded collections, collections on disk only, and disk capacity.
pub fn readyz(state: &SharedState) -> Result<ReadyzResponse> {
    state.ensure_available()?;

    let mut collections = Vec::new();
    let mut total_vectors = 0;
    for (name, handle) in state.collection_manager.loaded_collections() {
        let collection = state.read_collection(&name, &handle);
        total_vectors += collection.count();
        collections.push(loaded_health(name, &collection)?);
    }
    // Collections load lazily. One present on disk but not yet opened is listed with loaded false.
    for name in piramid_database::collection_names(&state.data_dir)? {
        if !state.collection_manager.contains_loaded(&name) {
            collections.push(unloaded_health(name));
        }
    }

    let disk_space = crate::disk::read_space(&state.data_dir)?;
    Ok(ReadyzResponse {
        version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: state.data_dir.clone(),
        total_collections: collections.len(),
        loaded_collections: state.collection_manager.len(),
        total_vectors,
        disk_total_bytes: disk_space.total_bytes,
        disk_available_bytes: disk_space.available_bytes,
        collections,
    })
}

fn loaded_health(name: String, collection: &Collection) -> Result<CollectionHealth> {
    let wal = wal_status(collection)?;
    Ok(CollectionHealth {
        name,
        loaded: true,
        count: Some(collection.count()),
        last_checkpoint: wal.last_checkpoint,
        checkpoint_age_secs: wal.checkpoint_age_secs,
        wal_size_bytes: wal.wal_size_bytes,
        schema_version: Some(collection.manifest.schema_version),
    })
}

fn unloaded_health(name: String) -> CollectionHealth {
    CollectionHealth {
        name,
        loaded: false,
        count: None,
        last_checkpoint: None,
        checkpoint_age_secs: None,
        wal_size_bytes: None,
        schema_version: None,
    }
}
