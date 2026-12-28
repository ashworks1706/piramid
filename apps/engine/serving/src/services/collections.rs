//! Collection lifecycle, compaction and index operations.

use std::time::Instant;

use piramid_core::error::Result;
use piramid_core::validation;
use piramid_database::Collection;

use super::duration::latency_ms;
use crate::services::api::{
    CollectionInfo, CollectionsResponse, CompactResponse, CountResponse, CreateCollectionRequest,
    DeleteCollectionResponse, IndexResponse, TrainIndexResponse,
};
use crate::state::SharedState;

/// Summaries of the collections loaded in memory.
pub fn list_collections(state: &SharedState) -> Result<CollectionsResponse> {
    state.ensure_available()?;

    let mut collections = Vec::new();
    for (name, handle) in state.collection_manager.loaded_collections() {
        let collection = state.read_collection(&name, &handle);
        collections.push(collection_info(&name, &collection));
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

    let handle = state.get_or_create_collection(&request.name)?;
    let collection = state.read_collection(&request.name, &handle);
    Ok(collection_info(&request.name, &collection))
}

/// Summary of one existing collection, opening it from disk if needed.
pub fn get_collection(state: &SharedState, collection_name: &str) -> Result<CollectionInfo> {
    state.ensure_available()?;

    let handle = state.get_existing_collection(collection_name)?;
    let collection = state.read_collection(collection_name, &handle);
    Ok(collection_info(collection_name, &collection))
}

/// Unload a collection and remove its record file and sidecars.
pub fn delete_collection(
    state: &SharedState,
    collection_name: &str,
) -> Result<DeleteCollectionResponse> {
    // otherwise you would be stuck: disk is full, and the only thing that helps is not allowed.
    // Deleting is allowed while low disk space has writes disabled.
    state.ensure_available()?;
    state.collection_manager.delete(collection_name)?;
    Ok(DeleteCollectionResponse { deleted: true })
}

/// Number of documents stored in one existing collection.
pub fn collection_count(state: &SharedState, collection_name: &str) -> Result<CountResponse> {
    state.ensure_available()?;

    let handle = state.get_existing_collection(collection_name)?;
    let collection = state.read_collection(collection_name, &handle);
    Ok(CountResponse {
        count: collection.count(),
    })
}

/// How a collection finds the candidates a query scores.
pub fn index_info(state: &SharedState, collection_name: &str) -> Result<IndexResponse> {
    state.ensure_available()?;
    validation::validate_collection_name(collection_name)?;

    let handle = state.get_existing_collection(collection_name)?;
    let collection = state.read_collection(collection_name, &handle);
    Ok(index_to_response(&collection))
}

/// Train the ivf index of a collection over every live document, replacing its centroids.
#[tracing::instrument(
    name = "train_index",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection_name)
)]
pub fn train_index(state: &SharedState, collection_name: &str) -> Result<TrainIndexResponse> {
    state.ensure_available()?;
    validation::validate_collection_name(collection_name)?;

    let handle = state.get_existing_collection(collection_name)?;
    let mut collection = state.write_collection(collection_name, &handle);

    let start = Instant::now();
    collection.train_ivf()?;
    let duration = start.elapsed();

    Ok(TrainIndexResponse {
        index: index_to_response(&collection),
        latency_ms: latency_ms(duration),
    })
}

/// Rewrite the record store of a collection, dropping dead entries.
#[tracing::instrument(
    name = "compact",
    target = "piramid::writes",
    skip_all,
    fields(collection = %collection_name)
)]
pub fn compact_collection(state: &SharedState, collection_name: &str) -> Result<CompactResponse> {
    state.ensure_available()?;

    let handle = state.get_existing_collection(collection_name)?;
    let mut collection = state.write_collection(collection_name, &handle);

    let start = Instant::now();
    let stats = piramid_database::compact(&mut collection)?;
    let duration = start.elapsed();

    tracing::info!(
        target: "piramid::writes",
        collection = %collection_name,
        documents = stats.documents,
        bytes_before = stats.bytes_before,
        bytes_after = stats.bytes_after,
        elapsed_ms = duration.as_millis(),
        "collection_compacted"
    );
    Ok(CompactResponse {
        documents: stats.documents,
        bytes_before: stats.bytes_before,
        bytes_after: stats.bytes_after,
        latency_ms: latency_ms(duration),
    })
}

fn collection_info(name: &str, collection: &Collection) -> CollectionInfo {
    let manifest = collection.manifest();
    CollectionInfo {
        name: name.to_string(),
        count: collection.count(),
        created_at: Some(manifest.created_at),
        updated_at: Some(manifest.updated_at),
        dimensions: manifest.dimensions,
        metric: manifest.metric.as_str().to_string(),
    }
}

fn index_to_response(collection: &Collection) -> IndexResponse {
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
