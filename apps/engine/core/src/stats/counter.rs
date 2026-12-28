//! The small operations every counter in this folder is built from.

// Relaxed means: the number itself is always right, but it promises nothing about the order of
// other memory. for counting thats enough, nobody decides something because of a metric. so say it
// once here, and everywhere else its just add, set and read.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const NANOS_PER_MILLI: f64 = 1e6;
const NANOS_PER_SECOND: f64 = 1e9;

/// Add an amount to a counter.
pub(super) fn add(counter: &AtomicU64, amount: u64) {
    counter.fetch_add(amount, Ordering::Relaxed);
}

/// Overwrite a gauge.
pub(super) fn set(gauge: &AtomicU64, value: u64) {
    gauge.store(value, Ordering::Relaxed);
}

/// Read a counter or a gauge.
pub(super) fn read(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}

/// Nanoseconds in a duration, clamped to u64::MAX.
pub(super) fn nanos(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
}

/// Mean milliseconds over count samples. None before the first sample.
pub(super) fn mean_ms(total_ns: u64, count: u64) -> Option<f32> {
    if count == 0 {
        return None;
    }
    Some((total_ns as f64 / count as f64 / NANOS_PER_MILLI) as f32)
}

/// Items per second. None before any time is recorded.
pub(super) fn per_second(items: u64, total_ns: u64) -> Option<f32> {
    if total_ns == 0 {
        return None;
    }
    Some((items as f64 * NANOS_PER_SECOND / total_ns as f64) as f32)
}

/// Part of a whole, from 0 to 1. None when the whole is zero.
pub(super) fn share(part: u64, whole: u64) -> Option<f32> {
    if whole == 0 {
        return None;
    }
    Some(part as f32 / whole as f32)
}
