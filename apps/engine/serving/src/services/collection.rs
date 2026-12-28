//! Collection lifecycle, compaction and index operations.

use std::time::Instant;

use crate::services::api::*;
use crate::state::SharedState;
use piramid_core::error::Result;
use piramid_core::stats::record_lock_read;
use piramid_core::validation;

fn collection_info(name: String, collection: &piramid_database::Collection) -> CollectionInfo {
    let meta = collection.manifest();
    CollectionInfo {
        name,
        count: collection.count(),
        created_at: Some(meta.created_at),
        updated_at: Some(meta.updated_at),
        dimensions: meta.dimensions,
        metric: meta.metric.as_str().to_string(),
    }
}

/// Summaries of the collections loaded in memory.
pub fn list_collections(state: &SharedState) -> Result<CollectionsResponse> {
    state.ensure_available()?;

    let mut collections = Vec::new();
    for (name, collection_handle) in state.collection_manager.loaded_collections() {
        let lock_start = Instant::now();
        let collection_guard = collection_handle.read();
        record_lock_read(
            state.collection_manager.tracker(&name).as_deref(),
            lock_start,
        );
        collections.push(collection_info(name, &collection_guard));
    }

    Ok(CollectionsResponse { collections })
}

/// Create a collection, or open it if it already exists, and return its summary.
pub fn create_collection(
    state: &SharedState,
    request: CreateCollectionRequest,
) -> Result<CollectionInfo> {
    state.ensure_available()?;
    validation::validate_collection_name(&request.name)?;

    let collection_handle = state.get_or_create_collection(&request.name)?;
    let lock_start = Instant::now();
    let collection_guard = collection_handle.read();
    record_lock_read(
        state.collection_manager.tracker(&request.name).as_deref(),
        lock_start,
    );
    Ok(collection_info(request.name, &collection_guard))
}

/// Summary of one existing collection, opening it from disk if needed.
pub fn get_collection(state: &SharedState, collection: String) -> Result<CollectionInfo> {
    state.ensure_available()?;

    let collection_handle = state.get_existing_collection(&collection)?;
    let lock_start = Instant::now();
    let collection_guard = collection_handle.read();
    record_lock_read(
        state.collection_manager.tracker(&collection).as_deref(),
        lock_start,
    );
    Ok(collection_info(collection, &collection_guard))
}

/// Unload a collection and remove its record file and sidecars.
pub fn delete_collection(
    state: &SharedState,
    collection: String,
) -> Result<DeleteCollectionResponse> {
    // otherwise you would be stuck: disk is full, and the only thing that helps is not allowed.
    // Deleting is allowed while low disk space has writes disabled.
    state.ensure_available()?;
    state.collection_manager.delete(&collection)?;
    Ok(DeleteCollectionResponse { deleted: true })
}

/// Number of documents stored in one existing collection.
pub fn collection_count(state: &SharedState, collection: String) -> Result<CountResponse> {
    state.ensure_available()?;

    let collection_handle = state.get_existing_collection(&collection)?;
    let lock_start = Instant::now();
    let collection_guard = collection_handle.read();
    record_lock_read(
        state.collection_manager.tracker(&collection).as_deref(),
        lock_start,
    );

    Ok(CountResponse {
        count: collection_guard.count(),
    })
}

fn index_response(collection: &piramid_database::Collection) -> IndexResponse {
    match collection.ivf_stats() {
        None => IndexResponse::Exact,
        Some(stats) => IndexResponse::Ivf {
            nlist: stats.nlist,
            nprobe: stats.nprobe,
            train_after: stats.train_after,
            list_sizes: stats.list_sizes,
        },
    }
}

/// How a collection finds the candidates a query scores.
pub fn index_info(state: &SharedState, collection: String) -> Result<IndexResponse> {
    state.ensure_available()?;
    validation::validate_collection_name(&collection)?;
    let collection_handle = state.get_existing_collection(&collection)?;
    let lock_start = Instant::now();
    let collection_guard = collection_handle.read();
    record_lock_read(
        state.collection_manager.tracker(&collection).as_deref(),
        lock_start,
    );
    Ok(index_response(&collection_guard))
}

/// Train the ivf index of a collection over every live document, replacing its centroids.
#[tracing::instrument(
    name = "train_index",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection)
)]
pub fn train_index(state: &SharedState, collection: String) -> Result<TrainIndexResponse> {
    state.ensure_available()?;
    validation::validate_collection_name(&collection)?;
    let collection_handle = state.get_existing_collection(&collection)?;
    let mut collection_guard = collection_handle.write();
    let start = Instant::now();
    collection_guard.train_ivf()?;
    let duration = start.elapsed();
    Ok(TrainIndexResponse {
        index: index_response(&collection_guard),
        latency_ms: duration.as_secs_f32() * 1000.0,
    })
}

/// Rewrite the record store of a collection, dropping dead entries.
#[tracing::instrument(
    name = "compact",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection)
)]
pub fn compact_collection(state: &SharedState, collection: String) -> Result<CompactResponse> {
    state.ensure_available()?;

    let collection_handle = state.get_existing_collection(&collection)?;
    let mut collection_guard = collection_handle.write();
    let start = Instant::now();
    let stats = piramid_database::compact(&mut collection_guard)?;
    let duration = start.elapsed();
    tracing::info!(
        target: "piramid::writes",
        collection=%collection,
        documents = stats.documents,
        bytes_before = stats.bytes_before,
        bytes_after = stats.bytes_after,
        elapsed_ms=duration.as_millis(),
        "collection_compacted"
    );

    Ok(CompactResponse {
        documents: stats.documents,
        bytes_before: stats.bytes_before,
        bytes_after: stats.bytes_after,
        latency_ms: duration.as_secs_f32() * 1000.0,
    })
}
