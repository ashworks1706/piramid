//! Nearest-neighbour, range and text search.

// normal search = "give me the best 10". range search = "give me everything better than 0.8". its
// the same thing with one more rule, so both go through search_batch(). text search = make a
// vector out of the text first, then its a normal search too.

use std::time::{Duration, Instant};

use piramid_core::error::Result;
use piramid_core::validation::{self, invalid_request};
use piramid_database::search::SearchParams;

use super::convert::{hit_to_response, parse_filter, parse_metric};
use super::duration::latency_ms;
use super::embeddings::{embed_query, require_embedder};
use super::MAX_BATCH_SIZE;
use crate::services::api::{
    FilterRequest, RangeSearchRequest, SearchRequest, SearchResponse, TextSearchRequest,
};
use crate::state::SharedState;

/// Search a collection with one or more query vectors.
#[tracing::instrument(
    name = "search",
    target = "piramid::search",
    skip_all,
    fields(
        collection = %collection_name,
        request_id = request_id,
        k = request.k,
        batch = request.vectors.len(),
        results = tracing::field::Empty,
        elapsed_ms = tracing::field::Empty,
    )
)]
pub fn search_vectors(
    state: &SharedState,
    collection_name: &str,
    request_id: &str,
    request: SearchRequest,
) -> Result<SearchResponse> {
    let query = BatchQuery {
        vectors: request.vectors,
        k: request.k,
        metric: request.metric,
        filter: request.filter,
        nprobe: request.nprobe,
        min_score: None,
    };
    search_batch(state, collection_name, request_id, query)
}

/// Search a collection for every document scoring at least min_score, up to k per query.
#[tracing::instrument(
    name = "range_search",
    target = "piramid::search",
    skip_all,
    fields(
        collection = %collection_name,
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
    collection_name: &str,
    request_id: &str,
    request: RangeSearchRequest,
) -> Result<SearchResponse> {
    let query = BatchQuery {
        vectors: request.vectors,
        k: request.k,
        metric: request.metric,
        filter: request.filter,
        nprobe: request.nprobe,
        min_score: Some(request.min_score),
    };
    search_batch(state, collection_name, request_id, query)
}

// the query has to go through the same model as the documents. two models speak two different
// languages, comparing their numbers says nothing.
/// Embed a query string, then search with the resulting vector.
#[tracing::instrument(
    name = "search_by_text",
    target = "piramid::search",
    skip_all,
    fields(collection = %collection_name, request_id = request_id)
)]
pub async fn search_by_text(
    state: &SharedState,
    collection_name: &str,
    request_id: &str,
    request: TextSearchRequest,
) -> Result<SearchResponse> {
    state.ensure_available()?;

    let handle = state.get_existing_collection(collection_name)?;
    let embedder = require_embedder(state)?;
    tracing::info!(
        target: "piramid::search",
        collection = %collection_name,
        "search_by_text_request"
    );
    let embedded = embed_query(state, embedder, &request.query).await?;

    let filter = parse_filter(request.filter)?;
    let collection = state.read_collection(collection_name, &handle);
    let metric = parse_metric(request.metric, collection.metric())?;
    let params = SearchParams {
        filter: filter.as_ref(),
        nprobe: request.nprobe,
        ..Default::default()
    };

    let start = Instant::now();
    let hits = collection.search(&embedded.vector, request.k, metric, params)?;
    let duration = start.elapsed();

    if is_slow(state, duration) {
        tracing::warn!(
            target: "piramid::search",
            collection = %collection_name,
            request_id = request_id,
            elapsed_ms = duration.as_millis(),
            "slow_text_search"
        );
    }
    record_search(state, collection_name, duration);
    Ok(SearchResponse {
        results: vec![hits.into_iter().map(hit_to_response).collect()],
        latency_ms: latency_ms(duration),
    })
}

/// What one batch of query vectors asks of a collection.
struct BatchQuery {
    vectors: Vec<Vec<f32>>,
    k: usize,
    metric: Option<String>,
    filter: Option<FilterRequest>,
    nprobe: Option<usize>,
    min_score: Option<f32>,
}

impl BatchQuery {
    fn validate(&self) -> Result<()> {
        if self.vectors.is_empty() {
            return Err(invalid_request("vectors must not be empty"));
        }
        validation::validate_batch_size(self.vectors.len(), MAX_BATCH_SIZE, "Search")?;
        validation::validate_vectors(&self.vectors)?;
        if self
            .min_score
            .is_some_and(|min_score| !min_score.is_finite())
        {
            return Err(invalid_request("min_score must be a finite number"));
        }
        Ok(())
    }
}

/// Validate the query, run it as one batch, and record its duration.
fn search_batch(
    state: &SharedState,
    collection_name: &str,
    request_id: &str,
    query: BatchQuery,
) -> Result<SearchResponse> {
    state.ensure_available()?;
    validation::validate_collection_name(collection_name)?;
    query.validate()?;
    let filter = parse_filter(query.filter)?;

    let handle = state.get_existing_collection(collection_name)?;
    let collection = state.read_collection(collection_name, &handle);
    let metric = parse_metric(query.metric, collection.metric())?;
    let params = SearchParams {
        filter: filter.as_ref(),
        nprobe: query.nprobe,
        min_score: query.min_score,
        ..Default::default()
    };

    let start = Instant::now();
    let hits_per_query = collection.search_batch(&query.vectors, query.k, metric, params)?;
    let duration = start.elapsed();

    if is_slow(state, duration) {
        tracing::warn!(
            target: "piramid::search",
            collection = %collection_name,
            request_id = request_id,
            elapsed_ms = duration.as_millis(),
            "slow_search"
        );
    }
    record_search(state, collection_name, duration);
    let total_hits: usize = hits_per_query.iter().map(Vec::len).sum();
    let span = tracing::Span::current();
    span.record("results", total_hits);
    span.record("elapsed_ms", duration.as_millis() as u64);

    Ok(SearchResponse {
        results: hits_per_query
            .into_iter()
            .map(|hits| hits.into_iter().map(hit_to_response).collect())
            .collect(),
        latency_ms: latency_ms(duration),
    })
}

fn is_slow(state: &SharedState, duration: Duration) -> bool {
    duration.as_millis() > state.slow_query_ms()
}

/// Adds the duration of a search to the average of its collection.
fn record_search(state: &SharedState, collection_name: &str, duration: Duration) {
    if let Some(tracker) = state.collection_manager.tracker(collection_name) {
        tracker.record_search(duration);
    }
}
