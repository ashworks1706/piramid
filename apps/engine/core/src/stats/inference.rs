//! Generation counters: requests, tokens, latency, decode speed, scheduler and cache state.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use super::counter::{add, mean_ms, nanos, per_second, read, set, share};

// we only save sums and counts, and the average is calculated when somebody asks. so recording is
// one tiny atomic add and never a lock, because this runs for every token.
/// Running totals and gauges of the inference engine, shared across threads.
#[derive(Debug, Default)]
pub struct InferenceMetrics {
    requests_admitted: AtomicU64,
    requests_finished: AtomicU64,
    requests_failed: AtomicU64,
    prompt_tokens: AtomicU64,
    cached_prompt_tokens: AtomicU64,
    generated_tokens: AtomicU64,
    first_token_count: AtomicU64,
    first_token_ns: AtomicU64,
    decode_steps: AtomicU64,
    decode_tokens: AtomicU64,
    decode_ns: AtomicU64,
    prefill_tokens: AtomicU64,
    prefill_ns: AtomicU64,
    preemptions: AtomicU64,
    queue_depth: AtomicU64,
    running: AtomicU64,
    last_batch_size: AtomicU64,
    kv_blocks_total: AtomicU64,
    kv_blocks_used: AtomicU64,
    kv_blocks_cached: AtomicU64,
    kv_evictions: AtomicU64,
    prefix_hit_tokens: AtomicU64,
    prefix_lookup_tokens: AtomicU64,
}

/// The values of an [InferenceMetrics] at one moment. Averages are None before their first sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InferenceMetricsSnapshot {
    /// Requests accepted into the queue.
    pub requests_admitted: u64,
    /// Requests that ended with a finish reason.
    pub requests_finished: u64,
    /// Requests that ended with an error.
    pub requests_failed: u64,
    /// Prompt tokens across admitted requests.
    pub prompt_tokens: u64,
    /// Prompt tokens served from shared cache pages.
    pub cached_prompt_tokens: u64,
    /// Tokens sampled across all requests.
    pub generated_tokens: u64,
    /// Mean time from admission to the first sampled token, in milliseconds.
    pub avg_time_to_first_token_ms: Option<f32>,
    /// Decode tokens per second across all decode work.
    pub decode_tokens_per_second: Option<f32>,
    /// Mean duration of a decode step, in milliseconds.
    pub avg_decode_step_ms: Option<f32>,
    /// Prefill tokens per second across all prefill work.
    pub prefill_tokens_per_second: Option<f32>,
    /// Sequences whose cache pages were taken back.
    pub preemptions: u64,
    /// Requests waiting for admission.
    pub queue_depth: u64,
    /// Sequences being generated.
    pub running: u64,
    /// Sequences in the most recent forward step.
    pub last_batch_size: u64,
    /// Pages in the key/value pool.
    pub kv_blocks_total: u64,
    /// Pages held by a sequence.
    pub kv_blocks_used: u64,
    /// Free pages that still carry a reusable prefix.
    pub kv_blocks_cached: u64,
    /// Prefix pages evicted to make room.
    pub kv_evictions: u64,
    /// Share of looked-up prompt tokens served from shared pages.
    pub prefix_hit_rate: Option<f32>,
}

/// Pool and scheduler gauges written after every step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EngineGauges {
    /// Requests waiting for admission.
    pub queue_depth: u64,
    /// Sequences being generated.
    pub running: u64,
    /// Pages in the key/value pool.
    pub kv_blocks_total: u64,
    /// Pages held by a sequence.
    pub kv_blocks_used: u64,
    /// Free pages that still carry a reusable prefix.
    pub kv_blocks_cached: u64,
    /// Prefix pages evicted since load.
    pub kv_evictions: u64,
    /// Prompt tokens served from shared pages since load.
    pub prefix_hit_tokens: u64,
    /// Prompt tokens looked up for sharing since load.
    pub prefix_lookup_tokens: u64,
}

impl InferenceMetrics {
    /// Count an admitted request and its prompt tokens.
    pub fn record_admitted(&self, prompt_tokens: u64) {
        add(&self.requests_admitted, 1);
        add(&self.prompt_tokens, prompt_tokens);
    }

    /// Count prompt tokens a sequence took from shared pages.
    pub fn record_cached_prompt(&self, tokens: u64) {
        add(&self.cached_prompt_tokens, tokens);
    }

    /// Count a sampled token.
    pub fn record_generated(&self) {
        add(&self.generated_tokens, 1);
    }

    /// Record the wait from admission to a request's first token.
    pub fn record_first_token(&self, elapsed: Duration) {
        add(&self.first_token_count, 1);
        add(&self.first_token_ns, nanos(elapsed));
    }

    // prefill and decode tokens can be in the same step, and we only have one time for both. so
    // split it by how many tokens each had. not perfectly true, but close enough to see a trend.
    /// Record one forward step: prefill and decode token counts, time split between them by count.
    pub fn record_step(
        &self,
        batch_size: u64,
        prefill_tokens: u64,
        decode_tokens: u64,
        elapsed: Duration,
    ) {
        let step_tokens = u128::from(prefill_tokens) + u128::from(decode_tokens);
        if step_tokens == 0 {
            return;
        }
        let step_ns = nanos(elapsed);
        let prefill_ns = u128::from(step_ns) * u128::from(prefill_tokens) / step_tokens;
        let prefill_ns = u64::try_from(prefill_ns).unwrap_or(step_ns);
        set(&self.last_batch_size, batch_size);
        add(&self.prefill_tokens, prefill_tokens);
        add(&self.prefill_ns, prefill_ns);
        if decode_tokens > 0 {
            add(&self.decode_steps, 1);
            add(&self.decode_tokens, decode_tokens);
            add(&self.decode_ns, step_ns - prefill_ns);
        }
    }

    /// Count a finished request.
    pub fn record_finished(&self) {
        add(&self.requests_finished, 1);
    }

    /// Count a failed request.
    pub fn record_failed(&self) {
        add(&self.requests_failed, 1);
    }

    /// Count a preempted sequence.
    pub fn record_preemption(&self) {
        add(&self.preemptions, 1);
    }

    /// Overwrite the scheduler and pool gauges.
    pub fn set_gauges(&self, gauges: EngineGauges) {
        set(&self.queue_depth, gauges.queue_depth);
        set(&self.running, gauges.running);
        set(&self.kv_blocks_total, gauges.kv_blocks_total);
        set(&self.kv_blocks_used, gauges.kv_blocks_used);
        set(&self.kv_blocks_cached, gauges.kv_blocks_cached);
        set(&self.kv_evictions, gauges.kv_evictions);
        set(&self.prefix_hit_tokens, gauges.prefix_hit_tokens);
        set(&self.prefix_lookup_tokens, gauges.prefix_lookup_tokens);
    }

    /// Read the current values.
    pub fn snapshot(&self) -> InferenceMetricsSnapshot {
        InferenceMetricsSnapshot {
            requests_admitted: read(&self.requests_admitted),
            requests_finished: read(&self.requests_finished),
            requests_failed: read(&self.requests_failed),
            prompt_tokens: read(&self.prompt_tokens),
            cached_prompt_tokens: read(&self.cached_prompt_tokens),
            generated_tokens: read(&self.generated_tokens),
            avg_time_to_first_token_ms: mean_ms(
                read(&self.first_token_ns),
                read(&self.first_token_count),
            ),
            decode_tokens_per_second: per_second(read(&self.decode_tokens), read(&self.decode_ns)),
            avg_decode_step_ms: mean_ms(read(&self.decode_ns), read(&self.decode_steps)),
            prefill_tokens_per_second: per_second(
                read(&self.prefill_tokens),
                read(&self.prefill_ns),
            ),
            preemptions: read(&self.preemptions),
            queue_depth: read(&self.queue_depth),
            running: read(&self.running),
            last_batch_size: read(&self.last_batch_size),
            kv_blocks_total: read(&self.kv_blocks_total),
            kv_blocks_used: read(&self.kv_blocks_used),
            kv_blocks_cached: read(&self.kv_blocks_cached),
            kv_evictions: read(&self.kv_evictions),
            prefix_hit_rate: share(
                read(&self.prefix_hit_tokens),
                read(&self.prefix_lookup_tokens),
            ),
        }
    }
}
