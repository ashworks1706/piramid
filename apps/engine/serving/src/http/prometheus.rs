//! Renders /api/metrics JSON into the Prometheus text exposition format.

// same numbers as /api/metrics, only written in the text format prometheus wants. it comes by
// every few seconds and picks them up, we never send anything ourselves.
//
// gauge = can go up and down, like a thermometer. counter = only goes up, like the km in a car.
//
// one function per group of numbers. to add a number, add one line to the table of its group.

use piramid_core::observability::prometheus::{MetricType, Registry};

use crate::services::api::{
    CollectionMetrics, EmbeddingMetricsResponse, GpuBudgetResponse, GpuMetricsResponse,
    GpuPoolResponse, HostMetricsResponse, InferenceMetricsResponse, MetricsResponse, WalStats,
};

/// Name, help text, and how to read the value from one item. None leaves the item out.
type LabelledGauge<T> = (&'static str, &'static str, fn(&T) -> Option<f64>);

/// Render a metrics snapshot in the Prometheus text format.
pub fn render(metrics: &MetricsResponse) -> String {
    let mut registry = Registry::new();
    render_totals(&mut registry, metrics);
    render_collections(&mut registry, &metrics.collections);
    render_wal(&mut registry, &metrics.wal_stats);
    render_embedding(&mut registry, &metrics.embedding);
    render_host(&mut registry, &metrics.host);
    render_gpus(&mut registry, &metrics.gpus);
    if let Some(budget) = &metrics.gpu_budget {
        render_gpu_budget(&mut registry, budget);
    }
    if let Some(inference) = &metrics.inference {
        render_inference(&mut registry, inference);
    }
    registry.render()
}

fn render_totals(registry: &mut Registry, metrics: &MetricsResponse) {
    registry.metric(
        "piramid_collections_total",
        "Number of collections currently loaded.",
        MetricType::Gauge,
        metrics.total_collections as f64,
    );
    registry.metric(
        "piramid_vectors_total",
        "Number of vectors across all loaded collections.",
        MetricType::Gauge,
        metrics.total_vectors as f64,
    );
}

fn render_collections(registry: &mut Registry, collections: &[CollectionMetrics]) {
    let gauges: [LabelledGauge<CollectionMetrics>; 6] = [
        (
            "piramid_collection_vectors",
            "Vectors in a collection.",
            |collection| Some(collection.vector_count as f64),
        ),
        (
            "piramid_collection_memory_bytes",
            "Approximate resident bytes for a collection.",
            |collection| Some(collection.memory_usage_bytes as f64),
        ),
        (
            "piramid_collection_insert_latency_ms",
            "Mean insert latency in milliseconds.",
            |collection| collection.insert_latency_ms.map(f64::from),
        ),
        (
            "piramid_collection_search_latency_ms",
            "Mean search latency in milliseconds.",
            |collection| collection.search_latency_ms.map(f64::from),
        ),
        (
            "piramid_collection_lock_read_ms",
            "Mean time waiting for a collection read lock, in milliseconds.",
            |collection| collection.lock_read_ms.map(f64::from),
        ),
        (
            "piramid_collection_lock_write_ms",
            "Mean time waiting for a collection write lock, in milliseconds.",
            |collection| collection.lock_write_ms.map(f64::from),
        ),
    ];
    render_labelled(registry, collections, &gauges, |collection| {
        ("collection", collection.name.clone())
    });
}

fn render_wal(registry: &mut Registry, wal_stats: &[WalStats]) {
    let gauges: [LabelledGauge<WalStats>; 2] = [
        (
            "piramid_wal_size_bytes",
            "Write-ahead log size for a collection.",
            |wal| wal.wal_size_bytes.map(|bytes| bytes as f64),
        ),
        (
            "piramid_wal_checkpoint_age_seconds",
            "Seconds since a collection last checkpointed.",
            |wal| wal.checkpoint_age_secs.map(|age_secs| age_secs as f64),
        ),
    ];
    render_labelled(registry, wal_stats, &gauges, |wal| {
        ("collection", wal.collection.clone())
    });
}

fn render_embedding(registry: &mut Registry, embedding: &EmbeddingMetricsResponse) {
    registry.metric(
        "piramid_embedding_requests_total",
        "Embedding requests issued to the provider.",
        MetricType::Counter,
        embedding.requests as f64,
    );
    registry.metric(
        "piramid_embedding_texts_total",
        "Texts submitted for embedding.",
        MetricType::Counter,
        embedding.texts as f64,
    );
    registry.optional_metric(
        "piramid_embedding_tokens_total",
        "Tokens reported by the embedding provider.",
        MetricType::Counter,
        embedding.total_tokens.map(|tokens| tokens as f64),
    );
    registry.optional_metric(
        "piramid_embedding_latency_ms",
        "Mean embedding request latency in milliseconds.",
        MetricType::Gauge,
        embedding.avg_latency_ms.map(f64::from),
    );
}

// leave it out and dont write 0. a 0 looks like "nothing to do", but the truth is "no idea".
/// Write the host readings, leaving out each one the server could not measure.
pub fn render_host(registry: &mut Registry, host: &HostMetricsResponse) {
    registry.optional_metric(
        "piramid_host_cpu_percent",
        "Processor use across every logical CPU of the host, from 0 to 100.",
        MetricType::Gauge,
        host.cpu_percent.map(f64::from),
    );
    registry.optional_metric(
        "piramid_host_memory_used_bytes",
        "Physical memory in use on the host.",
        MetricType::Gauge,
        host.memory_used_bytes.map(|bytes| bytes as f64),
    );
    registry.optional_metric(
        "piramid_host_memory_total_bytes",
        "Physical memory installed on the host.",
        MetricType::Gauge,
        host.memory_total_bytes.map(|bytes| bytes as f64),
    );
    registry.optional_metric(
        "piramid_process_cpu_percent",
        "Processor use of the server process as a share of every logical CPU of the host, from 0 to 100.",
        MetricType::Gauge,
        host.process_cpu_percent.map(f64::from),
    );
    registry.optional_metric(
        "piramid_process_resident_memory_bytes",
        "Resident memory of the server process.",
        MetricType::Gauge,
        host.process_resident_bytes.map(|bytes| bytes as f64),
    );
}

/// Writes one GPU reading per device labelled by its index, skipping ones it could not measure.
pub fn render_gpus(registry: &mut Registry, gpus: &[GpuMetricsResponse]) {
    let gauges: [LabelledGauge<GpuMetricsResponse>; 4] = [
        (
            "piramid_gpu_memory_used_bytes",
            "Device memory in use on a GPU.",
            |gpu| gpu.memory_used_bytes.map(|bytes| bytes as f64),
        ),
        (
            "piramid_gpu_memory_total_bytes",
            "Device memory installed on a GPU.",
            |gpu| gpu.memory_total_bytes.map(|bytes| bytes as f64),
        ),
        (
            "piramid_gpu_utilization_percent",
            "Share of the last sample period during which a kernel ran on a GPU, from 0 to 100.",
            |gpu| gpu.utilization_percent.map(f64::from),
        ),
        (
            "piramid_gpu_temperature_celsius",
            "Temperature of a GPU die in degrees Celsius.",
            |gpu| gpu.temperature_celsius.map(f64::from),
        ),
    ];
    render_labelled(registry, gpus, &gauges, |gpu| {
        ("gpu", gpu.index.to_string())
    });
}

/// Write the device memory budget and the capacity and use of each pool.
fn render_gpu_budget(registry: &mut Registry, budget: &GpuBudgetResponse) {
    registry.metric(
        "piramid_gpu_budget_usable_bytes",
        "Device memory the budget covers after the reserve.",
        MetricType::Gauge,
        budget.usable_bytes as f64,
    );
    let gauges: [LabelledGauge<GpuPoolResponse>; 2] = [
        (
            "piramid_gpu_pool_capacity_bytes",
            "Device memory a pool may hold.",
            |pool| Some(pool.capacity_bytes as f64),
        ),
        (
            "piramid_gpu_pool_used_bytes",
            "Device memory reserved in a pool.",
            |pool| Some(pool.used_bytes as f64),
        ),
    ];
    render_labelled(registry, &budget.pools, &gauges, |pool| {
        ("pool", pool.pool.to_string())
    });
}

fn render_inference(registry: &mut Registry, inference: &InferenceMetricsResponse) {
    let counters: [(&str, &str, u64); 8] = [
        (
            "piramid_inference_requests_admitted_total",
            "Generation requests accepted into the queue.",
            inference.requests_admitted,
        ),
        (
            "piramid_inference_requests_finished_total",
            "Generation requests that ended with a finish reason.",
            inference.requests_finished,
        ),
        (
            "piramid_inference_requests_failed_total",
            "Generation requests that ended with an error.",
            inference.requests_failed,
        ),
        (
            "piramid_inference_prompt_tokens_total",
            "Prompt tokens across admitted requests.",
            inference.prompt_tokens,
        ),
        (
            "piramid_inference_cached_prompt_tokens_total",
            "Prompt tokens served from shared key/value pages.",
            inference.cached_prompt_tokens,
        ),
        (
            "piramid_inference_generated_tokens_total",
            "Tokens generated.",
            inference.generated_tokens,
        ),
        (
            "piramid_inference_preemptions_total",
            "Sequences preempted for recompute.",
            inference.preemptions,
        ),
        (
            "piramid_kv_evictions_total",
            "Prefix pages evicted to make room.",
            inference.kv_evictions,
        ),
    ];
    for (name, help, value) in counters {
        registry.metric(name, help, MetricType::Counter, value as f64);
    }
    let gauges: [(&str, &str, u64); 6] = [
        (
            "piramid_inference_queue_depth",
            "Generation requests waiting for admission.",
            inference.queue_depth,
        ),
        (
            "piramid_inference_running",
            "Sequences being generated.",
            inference.running,
        ),
        (
            "piramid_inference_batch_size",
            "Sequences in the most recent forward step.",
            inference.last_batch_size,
        ),
        (
            "piramid_kv_blocks",
            "Pages in the key/value pool.",
            inference.kv_blocks_total,
        ),
        (
            "piramid_kv_blocks_used",
            "Key/value pages held by a sequence.",
            inference.kv_blocks_used,
        ),
        (
            "piramid_kv_blocks_cached",
            "Free key/value pages still carrying a reusable prefix.",
            inference.kv_blocks_cached,
        ),
    ];
    for (name, help, value) in gauges {
        registry.metric(name, help, MetricType::Gauge, value as f64);
    }
    let averages: [(&str, &str, Option<f32>); 5] = [
        (
            "piramid_inference_time_to_first_token_ms",
            "Mean time from admission to the first token, in milliseconds.",
            inference.avg_time_to_first_token_ms,
        ),
        (
            "piramid_inference_decode_tokens_per_second",
            "Decode tokens per second.",
            inference.decode_tokens_per_second,
        ),
        (
            "piramid_inference_decode_step_ms",
            "Mean decode step duration, in milliseconds.",
            inference.avg_decode_step_ms,
        ),
        (
            "piramid_inference_prefill_tokens_per_second",
            "Prefill tokens per second.",
            inference.prefill_tokens_per_second,
        ),
        (
            "piramid_kv_prefix_hit_ratio",
            "Share of looked-up prompt tokens served from shared pages.",
            inference.prefix_hit_rate,
        ),
    ];
    for (name, help, value) in averages {
        registry.optional_metric(name, help, MetricType::Gauge, value.map(f64::from));
    }
}

// ten collections = ten times the same number. prometheus tells them apart by a label:
// piramid_collection_vectors{collection="docs"} 42
/// Writes every gauge once per item, with the label that says which item it belongs to.
fn render_labelled<T>(
    registry: &mut Registry,
    items: &[T],
    gauges: &[LabelledGauge<T>],
    label: fn(&T) -> (&'static str, String),
) {
    for (name, help, read_value) in gauges {
        let samples = items
            .iter()
            .filter_map(|item| Some((vec![label(item)], read_value(item)?)));
        registry.metric_family(name, help, MetricType::Gauge, samples);
    }
}
