//! Readings and counters to the shapes /api/metrics answers with.

use piramid_core::stats::EmbedMetricsSnapshot;
use piramid_hardware::gpu::DeviceBudget;
use piramid_hardware::host::{GpuReading, HostReading};
use piramid_model::inference::InferenceManager;

use crate::services::api::{
    EmbeddingMetricsResponse, GpuBudgetResponse, GpuMetricsResponse, GpuPoolResponse,
    HostMetricsResponse, InferenceMetricsResponse,
};

/// The wire shape of a host reading.
pub fn host_to_response(reading: HostReading) -> HostMetricsResponse {
    HostMetricsResponse {
        cpu_percent: reading.cpu_percent,
        memory_used_bytes: reading.memory_used_bytes,
        memory_total_bytes: reading.memory_total_bytes,
        process_cpu_percent: reading.process_cpu_percent,
        process_resident_bytes: reading.process_resident_bytes,
    }
}

/// The wire shape of a GPU reading.
pub fn gpu_to_response(reading: GpuReading) -> GpuMetricsResponse {
    GpuMetricsResponse {
        index: reading.index,
        name: reading.name,
        memory_used_bytes: reading.memory_used_bytes,
        memory_total_bytes: reading.memory_total_bytes,
        utilization_percent: reading.utilization_percent,
        temperature_celsius: reading.temperature_celsius,
    }
}

/// The wire shape of the device memory budget.
pub fn gpu_budget_to_response(budget: &DeviceBudget) -> GpuBudgetResponse {
    let pools = budget
        .usage()
        .into_iter()
        .map(|usage| GpuPoolResponse {
            pool: usage.pool.as_str(),
            capacity_bytes: usage.capacity_bytes,
            used_bytes: usage.used_bytes,
        })
        .collect();
    GpuBudgetResponse {
        usable_bytes: budget.usable_bytes(),
        shared: budget.is_shared(),
        pools,
    }
}

/// The wire shape of the embedding counters.
pub fn embedding_metrics_to_response(snapshot: EmbedMetricsSnapshot) -> EmbeddingMetricsResponse {
    EmbeddingMetricsResponse {
        requests: snapshot.requests,
        texts: snapshot.texts,
        total_tokens: snapshot.total_tokens,
        avg_latency_ms: snapshot.avg_latency_ms,
    }
}

/// The wire shape of the generation counters of a loaded model.
pub fn inference_to_response(manager: &InferenceManager) -> InferenceMetricsResponse {
    let info = manager.info();
    let snapshot = manager.metrics().snapshot();
    InferenceMetricsResponse {
        model: info.name,
        device: info.device,
        requests_admitted: snapshot.requests_admitted,
        requests_finished: snapshot.requests_finished,
        requests_failed: snapshot.requests_failed,
        prompt_tokens: snapshot.prompt_tokens,
        cached_prompt_tokens: snapshot.cached_prompt_tokens,
        generated_tokens: snapshot.generated_tokens,
        avg_time_to_first_token_ms: snapshot.avg_time_to_first_token_ms,
        decode_tokens_per_second: snapshot.decode_tokens_per_second,
        avg_decode_step_ms: snapshot.avg_decode_step_ms,
        prefill_tokens_per_second: snapshot.prefill_tokens_per_second,
        preemptions: snapshot.preemptions,
        queue_depth: snapshot.queue_depth,
        running: snapshot.running,
        last_batch_size: snapshot.last_batch_size,
        kv_blocks_total: snapshot.kv_blocks_total,
        kv_blocks_used: snapshot.kv_blocks_used,
        kv_blocks_cached: snapshot.kv_blocks_cached,
        kv_evictions: snapshot.kv_evictions,
        prefix_hit_rate: snapshot.prefix_hit_rate,
    }
}
