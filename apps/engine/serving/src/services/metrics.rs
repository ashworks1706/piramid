//! The numbers /api/metrics and /metrics report.

use piramid_core::error::Result;
use piramid_database::Collection;

use super::convert::{
    embedding_metrics_to_response, gpu_budget_to_response, gpu_to_response, host_to_response,
    inference_to_response,
};
use super::wal::wal_status;
use crate::services::api::{CollectionMetrics, MetricsResponse, WalStats};
use crate::state::SharedState;

/// Metrics snapshot of every loaded collection, the configuration and embedding usage.
pub fn metrics(state: &SharedState) -> Result<MetricsResponse> {
    let mut collections = Vec::new();
    let mut wal_stats = Vec::new();
    let mut total_vectors = 0;
    for (name, handle) in state.collection_manager.loaded_collections() {
        let collection = state.read_collection(&name, &handle);
        total_vectors += collection.count();
        collections.push(collection_metrics(state, &name, &collection)?);
        wal_stats.push(collection_wal_stats(name, &collection)?);
    }

    let gpus = state.machine.gpus();
    Ok(MetricsResponse {
        total_collections: state.collection_manager.len(),
        total_vectors,
        collections,
        app_config: state.current_config(),
        wal_stats,
        embedding: embedding_metrics_to_response(state.embeddings.metrics().snapshot()),
        host: host_to_response(state.machine.host()),
        gpus: gpus.into_iter().map(gpu_to_response).collect(),
        gpu_budget: state
            .gpu
            .as_ref()
            .map(|gpu| gpu_budget_to_response(gpu.budget())),
        inference: state
            .inference
            .as_ref()
            .map(|manager| inference_to_response(manager)),
    })
}

fn collection_metrics(
    state: &SharedState,
    name: &str,
    collection: &Collection,
) -> Result<CollectionMetrics> {
    let mut metrics = CollectionMetrics {
        name: name.to_string(),
        vector_count: collection.count(),
        memory_usage_bytes: collection.memory_usage_bytes()?,
        insert_latency_ms: None,
        search_latency_ms: None,
        lock_read_ms: None,
        lock_write_ms: None,
    };
    if let Some(tracker) = state.collection_manager.tracker(name) {
        metrics.insert_latency_ms = tracker.avg_insert_latency_ms();
        metrics.search_latency_ms = tracker.avg_search_latency_ms();
        metrics.lock_read_ms = tracker.avg_lock_read_latency_ms();
        metrics.lock_write_ms = tracker.avg_lock_write_latency_ms();
    }
    Ok(metrics)
}

fn collection_wal_stats(name: String, collection: &Collection) -> Result<WalStats> {
    let wal = wal_status(collection)?;
    Ok(WalStats {
        collection: name,
        last_checkpoint: wal.last_checkpoint,
        checkpoint_age_secs: wal.checkpoint_age_secs,
        wal_size_bytes: wal.wal_size_bytes,
    })
}
