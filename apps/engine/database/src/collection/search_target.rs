//! Collection-level search: checks a query and its settings against the collection, then runs it.

use piramid_core::error::SearchError;
use piramid_core::{Hit, Result};
use piramid_hardware::compute::{ExecutionMode, Metric};

use super::Collection;
use crate::scorer::validate_scorable;
use crate::search::{SearchParams, SearchTarget};

/// The borrowed views of a collection that a search reads.
fn target(collection: &Collection) -> SearchTarget<'_> {
    SearchTarget {
        vectors: collection.vector_reader(),
        metadata: collection.metadata_view(),
        partitions: collection.resident.partitions(),
    }
}

// we could just calculate it, the math would work. but then hits from a dot search look like
// cosine scores and nobody notices.
/// Refuse a metric other than the one the collection was created with.
fn ensure_collection_metric(collection: &Collection, requested: Metric) -> Result<()> {
    let metric = collection.metric();
    if metric == requested {
        Ok(())
    } else {
        Err(SearchError::MetricMismatch {
            collection: metric,
            requested,
        }
        .into())
    }
}

/// Refuse an nprobe on a collection with an exact index, and one outside 1 to the trained nlist.
fn validate_nprobe(collection: &Collection, params: &SearchParams) -> Result<()> {
    let Some(nprobe) = params.nprobe else {
        return Ok(());
    };
    let Some(partitions) = collection.resident.partitions() else {
        return Err(SearchError::NotIvf {
            collection: collection.manifest.name.clone(),
            setting: "nprobe",
        }
        .into());
    };
    let nlist = partitions.nlist();
    if nprobe == 0 || nlist.is_some_and(|nlist| nprobe > nlist) {
        return Err(SearchError::InvalidNprobe {
            nprobe,
            nlist: nlist.unwrap_or(1),
        }
        .into());
    }
    Ok(())
}

/// The params with an Auto mode replaced by the configured execution mode of the collection.
fn resolve_mode<'a>(collection: &Collection, mut params: SearchParams<'a>) -> SearchParams<'a> {
    if matches!(params.mode, ExecutionMode::Auto) {
        params.mode = collection.config().execution;
    }
    params
}

/// Search one query. An Auto mode scores with the configured execution mode of the collection.
pub fn search(
    collection: &Collection,
    query: &[f32],
    k: usize,
    metric: Metric,
    params: SearchParams,
) -> Result<Vec<Hit>> {
    ensure_collection_metric(collection, metric)?;
    validate_nprobe(collection, &params)?;
    validate_scorable(metric, query)?;
    crate::search::search(
        &target(collection),
        query,
        k,
        metric,
        resolve_mode(collection, params),
        &|id| collection.get(id),
    )
}

/// Search many queries, in parallel when the search config of the collection allows.
pub fn search_batch(
    collection: &Collection,
    queries: &[Vec<f32>],
    k: usize,
    metric: Metric,
    params: SearchParams,
) -> Result<Vec<Vec<Hit>>> {
    ensure_collection_metric(collection, metric)?;
    validate_nprobe(collection, &params)?;
    for query in queries {
        validate_scorable(metric, query)?;
    }
    crate::search::search_batch(
        &target(collection),
        queries,
        k,
        metric,
        resolve_mode(collection, params),
        collection.config().search.parallel,
        &|id| collection.get(id),
    )
}
