//! The settings serve would start with.

use std::path::Path;

use serde::Serialize;

use super::build::INFERENCE_CANDLE;
use super::report::{on_off, value_or, Report};
use super::Bundle;
use crate::config::{Config, EmbeddingConfig, EmbeddingProvider, HardwareConfig, InferenceConfig};

const NO_DEVICE_OPENED: &str = "\
No device was opened. GPU memory, utilisation and the budget in use are reported by a
running server at GET /api/metrics.";

const NO_MODEL_LOADED: &str = "\
No model was loaded. The loaded model, its device, KV pages and generation counters are
reported by a running server at GET /api/model and GET /api/metrics.";

const INFERENCE_NOT_BUILT: &str = "Inference is enabled and this build has no inference-candle \
feature, so serve refuses to start.";

const PROVIDER_NOT_BUILT: &str = "The piramid provider needs the inference-candle feature, \
which this build lacks, so serve refuses to start.";

pub(super) fn add_runtime(report: &mut Report, bundle: &Bundle<'_>) {
    let startup = &bundle.config.startup;
    let config_file = bundle.config_file.map(Path::display);
    report.section("Runtime", 20);
    report.field("config_file", value_or(config_file, "none"));
    report.field("bind", &startup.bind);
    report.field("data_dir", &startup.data_dir);
    report.field("threads", startup.num_threads());
    report.field("execution", bundle.config.runtime.execution.as_str());
    report.field("slow_query_ms", startup.logging.slow_query_ms);
    report.field(
        "disk_min_free",
        value_or(startup.disk.min_free_bytes, "unset"),
    );
    report.blank();
}

pub(super) fn add_hardware(report: &mut Report, hardware: &HardwareConfig) {
    let gpu = &hardware.gpu;
    report.section("Hardware", 25);
    report.field("profile", hardware.profile.as_str());
    report.field(
        "memory_budget_bytes",
        value_or(hardware.memory_budget(), "unbounded"),
    );
    report.field(
        "gpu_memory_budget_bytes",
        value_or(hardware.gpu_memory_budget_bytes, "whole device"),
    );
    report.field("gpu.device_ordinal", gpu.device_ordinal);
    report.field("gpu.reserve_bytes", gpu.reserve_bytes);
    report.field("gpu.streams", gpu.streams);
    report.field("gpu.distance_block_size", gpu.distance_block_size);
    report.field("vram split", vram_split(hardware));
    report.blank();
    report.line(NO_DEVICE_OPENED);
    report.blank();
}

fn vram_split(hardware: &HardwareConfig) -> String {
    let vram = &hardware.vram;
    if vram.enabled {
        format!(
            "weights {} kv {} vectors {}",
            vram.weights_ratio, vram.kv_ratio, vram.vectors_ratio
        )
    } else {
        "off, every pool draws from one budget".to_owned()
    }
}

pub(super) fn add_inference(
    report: &mut Report,
    inference: &InferenceConfig,
    hardware: &HardwareConfig,
) {
    report.section("Inference", 25);
    add_model(report, inference, hardware);
    add_batching(report, inference);
    add_kv_cache(report, inference);
    report.blank();
    if inference.enabled && !INFERENCE_CANDLE {
        report.line(INFERENCE_NOT_BUILT);
    }
    report.line(NO_MODEL_LOADED);
    report.blank();
}

fn add_model(report: &mut Report, inference: &InferenceConfig, hardware: &HardwareConfig) {
    let model_path = inference.model_path.as_deref().map(path_presence);
    let tokenizer_path = inference.tokenizer_path.as_deref().map(path_presence);
    let device = inference.resolved_device(hardware);
    let device_note = if inference.device.is_none() {
        " (unset, from the hardware profile)"
    } else {
        ""
    };
    report.field("enabled", inference.enabled);
    report.field("model_path", value_or(model_path, "unset"));
    report.field(
        "model_name",
        value_or(
            inference.model_name.as_ref(),
            "unset, the model_path directory name",
        ),
    );
    report.field(
        "tokenizer_path",
        value_or(tokenizer_path, "unset, the model_path directory"),
    );
    report.field(
        "architecture",
        value_or(
            inference.architecture.as_ref(),
            "unset, read from the checkpoint",
        ),
    );
    report.field("device", format!("{device}{device_note}"));
    report.field("dtype", setting_name(&inference.dtype));
    report.field("max_sequence_length", inference.max_sequence_length);
    report.field("warmup", inference.warmup);
}

fn add_batching(report: &mut Report, inference: &InferenceConfig) {
    let batching = &inference.batching;
    report.field(
        "batching",
        format!(
            "continuous {}, chunked_prefill {}",
            on_off(batching.continuous),
            on_off(batching.chunked_prefill)
        ),
    );
    report.field("max_batch_size", batching.max_batch_size);
    report.field("max_queue_depth", batching.max_queue_depth);
    report.field("max_batched_tokens", batching.max_batched_tokens);
    report.field(
        "queue_timeout_ms",
        value_or(batching.queue_timeout_ms, "none, waits forever"),
    );
}

fn add_kv_cache(report: &mut Report, inference: &InferenceConfig) {
    let kv_cache = &inference.kv_cache;
    report.field("kv_cache.max_bytes", value_or(kv_cache.max_bytes, "unset"));
    report.field("kv_cache.device_fraction", kv_cache.device_fraction);
    report.field("kv_cache.page_size", kv_cache.page_size);
    report.field("kv_cache.dtype", setting_name(&kv_cache.dtype));
    report.field("kv_cache.prefix_sharing", kv_cache.prefix_sharing);
    report.field("kv_cache.preemption", setting_name(&kv_cache.preemption));
}

pub(super) fn add_embedding(report: &mut Report, embedding: Option<&EmbeddingConfig>) {
    report.section("Embedding", 11);
    let Some(embedding) = embedding else {
        report.line("No provider is configured. The server does not embed text.");
        report.blank();
        return;
    };
    report.field("provider", embedding.provider);
    report.field("model", &embedding.model);
    match embedding.provider {
        EmbeddingProvider::Piramid => add_local_provider(report, embedding),
        EmbeddingProvider::OpenAI | EmbeddingProvider::Ollama => {
            add_remote_provider(report, embedding);
        }
    }
    let cache = if embedding.cache.enabled {
        format!("on, {} entries", embedding.cache.entries)
    } else {
        "off".to_owned()
    };
    report.field("cache", cache);
    report.blank();
    if embedding.provider == EmbeddingProvider::Piramid && !INFERENCE_CANDLE {
        report.line(PROVIDER_NOT_BUILT);
        report.blank();
    }
}

/// The options of the provider that runs inside this process.
fn add_local_provider(report: &mut Report, embedding: &EmbeddingConfig) {
    match embedding.piramid_options() {
        Ok(options) => {
            report.field("device", options.device);
            report.field("dtype", setting_name(&options.dtype));
            report.field("max_tokens", options.max_tokens);
        }
        Err(error) => report.field("options", error),
    }
}

/// The options of a provider reached over HTTP.
fn add_remote_provider(report: &mut Report, embedding: &EmbeddingConfig) {
    let timeout = embedding.timeout.map(|seconds| format!("{seconds}s"));
    report.field(
        "base_url",
        value_or(embedding.base_url.as_ref(), "unset, the provider default"),
    );
    report.field("timeout", value_or(timeout, "unset"));
}

pub(super) fn add_resolved_configuration(report: &mut Report, config: &Config) {
    report.section("Resolved configuration", 0);
    match yaml_serde::to_string(config) {
        Ok(yaml) => report.yaml(&yaml),
        Err(error) => report.line(format!("failed to serialize configuration: {error}")),
    }
}

/// A path followed by whether it exists on this machine.
fn path_presence(path: &str) -> String {
    if Path::new(path).exists() {
        path.to_owned()
    } else {
        format!("{path} (missing on this machine)")
    }
}

/// The name a configuration file uses for a setting value.
fn setting_name(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(other) => other.to_string(),
        Err(error) => format!("unrepresentable: {error}"),
    }
}
