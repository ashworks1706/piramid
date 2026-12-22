//! Engine worker step progress checks that do not require a decoder backend.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "assertions in tests"
)]

use std::time::Duration;

use piramid_core::error::InferenceError;
use piramid_model::inference::batching::scheduler::PlannedEntry;
use piramid_model::inference::batching::worker::{step_progress, Caller};
use piramid_model::inference::batching::{Scheduler, SchedulerLimits};
use piramid_model::inference::kv_cache::BlockAllocator;

fn limits() -> SchedulerLimits {
    SchedulerLimits {
        max_batch_size: 8,
        max_queue_depth: 16,
        max_batched_tokens: 64,
        continuous: true,
        chunked_prefill: true,
        prefill_chunk_tokens: 5,
        queue_timeout: Some(Duration::from_secs(30)),
        max_sequence_length: 200,
    }
}

#[test]
fn a_planned_sequence_that_is_not_running_fails_the_step() {
    let scheduler: Scheduler<Caller> = Scheduler::new(limits(), BlockAllocator::new(4, 4, false));
    let entries = [PlannedEntry {
        id: 7,
        tokens: 1,
        first_step: false,
        samples: true,
    }];
    let error = step_progress(&scheduler, &entries, 32).unwrap_err();
    assert!(matches!(error, InferenceError::Runtime(_)), "{error}");
    assert!(error
        .to_string()
        .contains("planned sequence 7 is not running"));
}
