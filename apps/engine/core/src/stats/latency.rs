//! Moving averages of operation latency, per collection.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Samples that are averaged plainly before the average starts to move.
const PLAIN_MEAN_SAMPLES: u64 = 5;

/// Moving average of one kind of duration. Clones share the same counters.
#[derive(Debug, Clone, Default)]
struct MovingAverage {
    // Microseconds, held as integers. The average is read only once its count is non-zero.
    average_us: Arc<AtomicU64>,
    count: Arc<AtomicU64>,
}

impl MovingAverage {
    /// Fold one duration into the average.
    fn record(&self, duration: Duration) {
        let sample_us = duration.as_micros() as u64;
        let count = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let average_us = self.average_us.load(Ordering::Relaxed);

        // the new average is 4 parts old and 1 part new. so if it gets slow now, you see it after
        // a few requests. a normal average over a million requests would barely move.
        // A plain mean for the first five samples, then an exponential moving average.
        let next_average_us = if count <= PLAIN_MEAN_SAMPLES {
            (average_us * (count - 1) + sample_us) / count
        } else {
            (average_us * 4 + sample_us) / 5
        };
        self.average_us.store(next_average_us, Ordering::Relaxed);
    }

    /// The average in milliseconds. None before the first sample.
    fn average_ms(&self) -> Option<f32> {
        if self.count.load(Ordering::Relaxed) == 0 {
            return None;
        }
        Some(self.average_us.load(Ordering::Relaxed) as f32 / 1000.0)
    }
}

/// Moving-average latencies for inserts, searches and lock waits. Clones share the same counters.
#[derive(Debug, Clone, Default)]
pub struct LatencyTracker {
    insert: MovingAverage,
    search: MovingAverage,
    lock_read: MovingAverage,
    lock_write: MovingAverage,
}

impl LatencyTracker {
    /// A tracker with no samples.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold an insert duration into its average.
    pub fn record_insert(&self, duration: Duration) {
        self.insert.record(duration);
    }

    /// Fold a search duration into its average.
    pub fn record_search(&self, duration: Duration) {
        self.search.record(duration);
    }

    /// Fold a read-lock wait into its average.
    pub fn record_lock_read(&self, duration: Duration) {
        self.lock_read.record(duration);
    }

    /// Fold a write-lock wait into its average.
    pub fn record_lock_write(&self, duration: Duration) {
        self.lock_write.record(duration);
    }

    /// Average insert latency in milliseconds. None before the first sample.
    pub fn avg_insert_latency_ms(&self) -> Option<f32> {
        self.insert.average_ms()
    }

    /// Average search latency in milliseconds. None before the first sample.
    pub fn avg_search_latency_ms(&self) -> Option<f32> {
        self.search.average_ms()
    }

    /// Average read-lock wait in milliseconds. None before the first sample.
    pub fn avg_lock_read_latency_ms(&self) -> Option<f32> {
        self.lock_read.average_ms()
    }

    /// Average write-lock wait in milliseconds. None before the first sample.
    pub fn avg_lock_write_latency_ms(&self) -> Option<f32> {
        self.lock_write.average_ms()
    }
}
