//! Durations in the units the API answers in.

use std::time::Duration;

/// Milliseconds as f32, the type of every latency_ms field.
pub(super) fn latency_ms(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.0
}

/// Milliseconds as f64, the type of the generation timings.
pub(super) fn timing_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
