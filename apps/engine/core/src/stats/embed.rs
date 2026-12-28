//! Embedding throughput counters.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use super::counter::{add, mean_ms, nanos, read};

/// Running totals of embedding requests, shared across threads.
#[derive(Default)]
pub struct EmbedMetrics {
    requests: AtomicU64,
    texts: AtomicU64,
    total_tokens: AtomicU64,
    // not every provider tells us the tokens. "0 tokens" would be a lie, so count how many told
    // us, and if its nobody we say None.
    requests_with_tokens: AtomicU64,
    total_latency_ns: AtomicU64,
}

/// The totals of an [EmbedMetrics] at one moment.
#[derive(Debug, Clone, Copy)]
pub struct EmbedMetricsSnapshot {
    /// Embedding requests recorded.
    pub requests: u64,
    /// Texts embedded across all requests.
    pub texts: u64,
    /// Tokens the providers reported, summed; None before any request reports a count.
    pub total_tokens: Option<u64>,
    /// Mean latency per request in milliseconds. None before any request is recorded.
    pub avg_latency_ms: Option<f32>,
}

impl EmbedMetrics {
    /// Adds counts and elapsed time to the totals.
    pub fn record(
        &self,
        request_count: u64,
        text_count: u64,
        token_count: Option<u64>,
        latency: Duration,
    ) {
        add(&self.requests, request_count);
        add(&self.texts, text_count);
        if let Some(tokens) = token_count {
            add(&self.total_tokens, tokens);
            add(&self.requests_with_tokens, request_count);
        }
        add(&self.total_latency_ns, nanos(latency));
    }

    /// Read the current totals.
    pub fn snapshot(&self) -> EmbedMetricsSnapshot {
        let requests = read(&self.requests);
        let has_token_counts = read(&self.requests_with_tokens) > 0;
        EmbedMetricsSnapshot {
            requests,
            texts: read(&self.texts),
            total_tokens: has_token_counts.then(|| read(&self.total_tokens)),
            avg_latency_ms: mean_ms(read(&self.total_latency_ns), requests),
        }
    }
}
