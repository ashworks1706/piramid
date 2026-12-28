//! The fields of the server responses the console shows, mirroring serving::services::api.

// the structs here are a copy of only the fields we show. a new field in the server doesnt break
// us.

use serde::Deserialize;

/// Everything one refresh collects.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The metrics response.
    pub metrics: Metrics,
    /// The readiness response.
    pub ready: Readyz,
    /// The collection list response.
    pub list: CollectionList,
}

/// The version response, read once at startup.
#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    /// The server version.
    pub version: String,
    /// The commit the server was built from, if known.
    pub git_commit: Option<String>,
}

/// The metrics response.
#[derive(Debug, Clone, Deserialize)]
pub struct Metrics {
    /// The counters of each open collection.
    pub collections: Vec<CollectionMetrics>,
    /// The durability state of each open collection.
    pub wal_stats: Vec<WalStats>,
    /// Host readings.
    pub host: HostMetrics,
    /// One entry per GPU the server measured. Empty when the server left the list out.
    #[serde(default)]
    pub gpus: Vec<GpuMetrics>,
    /// How the device memory budget is divided and used. None when the server has no GPU open.
    pub gpu_budget: Option<GpuBudget>,
    /// Generation counters and scheduler state. None when the server has no model loaded.
    pub inference: Option<InferenceMetrics>,
}

/// Generation counters and scheduler and key/value cache state. Absent averages are unmeasured.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InferenceMetrics {
    /// Checkpoint name of the loaded model.
    pub model: String,
    /// The device the model runs on.
    pub device: String,
    /// Mean time from admission to the first token, in milliseconds.
    pub avg_time_to_first_token_ms: Option<f32>,
    /// Decode tokens per second.
    pub decode_tokens_per_second: Option<f32>,
    /// Sequences preempted for recompute.
    pub preemptions: u64,
    /// Requests waiting for admission.
    pub queue_depth: u64,
    /// Sequences being generated.
    pub running: u64,
    /// Sequences in the most recent step.
    pub last_batch_size: u64,
    /// Pages in the key/value pool.
    pub kv_blocks_total: u64,
    /// Pages held by a sequence.
    pub kv_blocks_used: u64,
    /// Free pages still carrying a reusable prefix.
    pub kv_blocks_cached: u64,
    /// Prefix pages evicted to make room.
    pub kv_evictions: u64,
    /// Share of looked-up prompt tokens served from shared pages.
    pub prefix_hit_rate: Option<f32>,
}

/// The device memory budget: the bytes it covers and the use of each pool drawing from it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GpuBudget {
    /// Bytes the budget covers after the reserve.
    pub usable_bytes: u64,
    /// Whether every pool draws from one shared budget.
    pub shared: bool,
    /// Capacity and use of each pool, in the order the server sends them.
    pub pools: Vec<GpuPool>,
}

/// One pool of the device memory budget. Under a shared budget the capacity is the whole budget.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GpuPool {
    /// The pool name: weights, kv_cache or vectors.
    pub pool: String,
    /// Bytes the pool may use.
    pub capacity_bytes: u64,
    /// Bytes the pool uses.
    pub used_bytes: u64,
}

/// Processor and memory use of the host and the server process. Absent fields are unmeasured.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct HostMetrics {
    /// Processor use of the whole host, 0 to 100.
    pub cpu_percent: Option<f32>,
    /// Host memory in use, in bytes.
    pub memory_used_bytes: Option<u64>,
    /// Host memory installed, in bytes.
    pub memory_total_bytes: Option<u64>,
    /// Server process processor use, in percent.
    pub process_cpu_percent: Option<f32>,
    /// Server process resident memory, in bytes.
    pub process_resident_bytes: Option<u64>,
}

/// Memory, utilisation and temperature of one GPU. Absent fields are unmeasured.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GpuMetrics {
    /// The device ordinal.
    pub index: u32,
    /// The device name.
    pub name: Option<String>,
    /// Device memory in use, in bytes.
    pub memory_used_bytes: Option<u64>,
    /// Device memory installed, in bytes.
    pub memory_total_bytes: Option<u64>,
    /// Device utilisation, 0 to 100.
    pub utilization_percent: Option<f32>,
    /// Device temperature, in degrees Celsius.
    pub temperature_celsius: Option<f32>,
}

/// What a compaction kept and reclaimed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Compacted {
    /// Number of live documents written to the compacted record store.
    pub documents: usize,
    /// Size of the record store before compaction, in bytes.
    pub bytes_before: u64,
    /// Size of the record store after compaction, in bytes.
    pub bytes_after: u64,
}

/// The counters of one collection. The server sends every Option here as null, not omitted.
#[derive(Debug, Clone, Deserialize)]
pub struct CollectionMetrics {
    /// The collection name.
    pub name: String,
    /// Number of stored documents.
    pub vector_count: usize,
    /// Approximate resident size of records, offsets, vectors and metadata, in bytes.
    pub memory_usage_bytes: usize,
    /// Moving average of insert duration, in milliseconds.
    #[serde(deserialize_with = "Option::deserialize")]
    pub insert_latency_ms: Option<f32>,
    /// Moving average of search duration, in milliseconds.
    #[serde(deserialize_with = "Option::deserialize")]
    pub search_latency_ms: Option<f32>,
    /// Moving average of read-lock wait, in milliseconds.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lock_read_ms: Option<f32>,
    /// Moving average of write-lock wait, in milliseconds.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lock_write_ms: Option<f32>,
}

/// The durability state of one collection. Every Option here is null, not omitted.
#[derive(Debug, Clone, Deserialize)]
pub struct WalStats {
    /// The collection name.
    pub collection: String,
    /// Seconds since the last checkpoint.
    #[serde(deserialize_with = "Option::deserialize")]
    pub checkpoint_age_secs: Option<u64>,
    /// Size of the write-ahead log file, in bytes.
    #[serde(deserialize_with = "Option::deserialize")]
    pub wal_size_bytes: Option<u64>,
}

/// The collection list response: a summary of each open collection.
#[derive(Debug, Clone, Deserialize)]
pub struct CollectionList {
    /// One summary per open collection.
    pub collections: Vec<CollectionInfo>,
}

/// The summary of one open collection. Every Option here is null, not omitted.
#[derive(Debug, Clone, Deserialize)]
pub struct CollectionInfo {
    /// The collection name.
    pub name: String,
    /// Vector width of the collection, null until the first vector is stored.
    #[serde(deserialize_with = "Option::deserialize")]
    pub dimensions: Option<usize>,
    /// The metric every search of the collection scores with, as the configuration names it.
    pub metric: String,
}

/// The readiness response.
#[derive(Debug, Clone, Deserialize)]
pub struct Readyz {
    /// The health of each collection, loaded or on disk only.
    pub collections: Vec<CollectionHealth>,
}

/// One collection as readiness sees it.
#[derive(Debug, Clone, Deserialize)]
pub struct CollectionHealth {
    /// The collection name.
    pub name: String,
    /// True when the collection is open in memory.
    pub loaded: bool,
    /// Whether the collection passed its integrity check, when reported.
    pub integrity_ok: Option<bool>,
    /// The error reported for the collection, if any.
    pub error: Option<String>,
}
