//! Nearest-neighbour and range search over query vectors.

// normal search = "give me the best 10". range search = "give me everything better than 0.8". its
// the same thing with one more rule, so both go through run().

use std::collections::HashMap;
use std::time::Instant;

use crate::services::api::{RangeSearchRequest, SearchRequest, SearchResponse};
use crate::services::convert::{hit_to_response, parse_filter, parse_metric};
use crate::state::SharedState;
use piramid_core::error::{Result, ServerError};
use piramid_core::stats::record_lock_read;
use piramid_core::validation;

use super::MAX_BATCH_SIZE;

/// What one batch of query vectors asks of a collection.
struct Query {
    vectors: Vec<Vec<f32>>,
    k: usize,
    metric: Option<String>,
    filter: Option<HashMap<String, HashMap<String, serde_json::Value>>>,
    nprobe: Option<usize>,
    min_score: Option<f32>,
}

/// Search a collection with one or more query vectors.
#[tracing::instrument(
    name = "search",
    target = "piramid::search",
    skip_all,
    fields(
        collection = %collection,
        request_id = request_id,
        k = request.k,
        batch = request.vectors.len(),
        results = tracing::field::Empty,
        elapsed_ms = tracing::field::Empty,
    )
)]
pub fn search_vectors(
    state: &SharedState,
    collection: String,
    request_id: &str,
    request: SearchRequest,
) -> Result<SearchResponse> {
    let SearchRequest {
        vectors,
        k,
        metric,
        filter,
        nprobe,
    } = request;
    run(
        state,
        &collection,
        request_id,
        Query {
            vectors,
            k,
            metric,
            filter,
            nprobe,
            min_score: None,
        },
    )
}

/// Search a collection for every document scoring at least min_score, up to k per query.
#[tracing::instrument(
    name = "range_search",
    target = "piramid::search",
    skip_all,
    fields(
        collection = %collection,
        request_id = request_id,
        k = request.k,
        min_score = request.min_score,
        batch = request.vectors.len(),
        results = tracing::field::Empty,
        elapsed_ms = tracing::field::Empty,
    )
)]
pub fn range_search_vectors(
    state: &SharedState,
    collection: String,
    request_id: &str,
    request: RangeSearchRequest,
) -> Result<SearchResponse> {
    let RangeSearchRequest {
        vectors,
        min_score,
        k,
        metric,
        filter,
        nprobe,
    } = request;
    run(
        state,
        &collection,
        request_id,
        Query {
            vectors,
            k,
            metric,
            filter,
            nprobe,
            min_score: Some(min_score),
        },
    )
}

/// Validate the query, run it as one batch, and record its duration.
fn run(
    state: &SharedState,
    collection: &str,
    request_id: &str,
    query: Query,
) -> Result<SearchResponse> {
    state.ensure_available()?;
    validation::validate_collection_name(collection)?;

    let Query {
        vectors,
        k,
        metric,
        filter,
        nprobe,
        min_score,
    } = query;
    if vectors.is_empty() {
        return Err(ServerError::InvalidRequest("vectors must not be empty".to_string()).into());
    }
    validation::validate_batch_size(vectors.len(), MAX_BATCH_SIZE, "Search")?;
    validation::validate_vectors(&vectors)?;
    if min_score.is_some_and(|min_score| !min_score.is_finite()) {
        return Err(
            ServerError::InvalidRequest("min_score must be a finite number".to_string()).into(),
        );
    }

    let filter = parse_filter(filter)?;

    let collection_handle = state.get_existing_collection(collection)?;
    let lock_start = Instant::now();
    let collection_guard = collection_handle.read();
    record_lock_read(
        state.collection_manager.tracker(collection).as_deref(),
        lock_start,
    );
    let metric = parse_metric(metric, collection_guard.metric())?;

    let params = piramid_database::search::SearchParams {
        filter: filter.as_ref(),
        nprobe,
        min_score,
        ..Default::default()
    };

    let start = Instant::now();
    let batch_results = collection_guard.search_batch(&vectors, k, metric, params)?;
    let duration = start.elapsed();

    if duration.as_millis() > state.slow_query_ms() {
        tracing::warn!(
            target: "piramid::search",
            collection = %collection,
            request_id = request_id,
            elapsed_ms = duration.as_millis(),
            "slow_search"
        );
    }
    if let Some(tracker) = state.collection_manager.tracker(collection) {
        tracker.record_search(duration);
    }
    let span = tracing::Span::current();
    span.record("results", batch_results.iter().map(Vec::len).sum::<usize>());
    span.record("elapsed_ms", duration.as_millis() as u64);

    Ok(SearchResponse {
        results: batch_results
            .into_iter()
            .map(|results| results.into_iter().map(hit_to_response).collect())
            .collect(),
        latency_ms: duration.as_secs_f32() * 1000.0,
    })
}
