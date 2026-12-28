//! The engine start on the candle runtime.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use piramid_core::config::InferenceConfig;
use piramid_core::error::InferenceError;
use piramid_core::stats::InferenceMetrics;
use piramid_hardware::gpu::{GpuManager, MemoryPool, Reservation};
use tokio::sync::mpsc;

use super::{EngineSetup, RunningEngine};
use crate::inference::architecture::{DecoderModel, ModelSpec, StepBatch, StepSequence};
use crate::inference::backends::candle::loader::{load_decoder, weight_precision};
use crate::inference::backends::tokenizers::JsonTokenizer;
use crate::inference::batching::scheduler::{Scheduler, SchedulerLimits};
use crate::inference::batching::worker::{self, WorkerContext};
use crate::inference::forward::{Driver, SequenceProgress};
use crate::inference::kv_cache::{BlockAllocator, KvLayout};
use crate::inference::tokenizer::Tokenizer;

// the order: tokenizer, reserve the weights, load them, reserve the cache with what is left,
// warm up, and last the thread.
/// Load the model and start the thread that runs it.
pub(crate) fn start(setup: EngineSetup<'_>) -> Result<RunningEngine, InferenceError> {
    let config = setup.config;
    let tokenizer: Arc<dyn Tokenizer> = Arc::new(JsonTokenizer::load(setup.tokenizer_dir)?);
    let eos_token_ids = eos_set(
        &setup.spec.eos_token_ids,
        setup.eos_text,
        tokenizer.as_ref(),
    )?;

    let gpu = gpu_for_device(setup.device, setup.gpu)?;
    let mut reservations = Vec::new();
    if let Some(gpu) = gpu {
        // reserve before loading. better to hear "doesnt fit" now than crash with out of memory
        // in the middle.
        reservations.push(reserve_weights(gpu, config, &setup.spec)?);
    }
    let loaded = load_decoder(
        setup.dir,
        setup.spec,
        setup.device,
        config.dtype,
        config.kv_cache.dtype,
    )?;
    let mut model = loaded.model;

    // weights first, and the cache gets what is left. the weights cant shrink, but a smaller cache
    // only means fewer people at the same time.
    let layout = model.kv_layout();
    let page_size = config.kv_cache.page_size;
    let kv_blocks = cache_blocks(config, &layout, gpu)?;
    if let Some(gpu) = gpu {
        let bytes = (kv_blocks * page_size * layout.bytes_per_token()) as u64;
        reservations.push(reserve(gpu, MemoryPool::KvCache, bytes, "key/value cache")?);
    }
    model.allocate_cache(kv_blocks * page_size)?;

    let mut driver = Driver::new(model, setup.hook);
    if config.warmup {
        warm_up(&mut driver)?;
    }

    let scheduler = Scheduler::new(
        scheduler_limits(config),
        BlockAllocator::new(kv_blocks, page_size, config.kv_cache.prefix_sharing),
    );
    let metrics = Arc::new(InferenceMetrics::default());
    let context = WorkerContext {
        tokenizer: tokenizer.clone(),
        eos_token_ids,
        metrics: metrics.clone(),
        chunk_tokens: config.fusion.chunk_tokens,
        max_sequence_length: config.max_sequence_length,
    };
    let (commands, receiver) = mpsc::unbounded_channel();
    // a real thread and not a tokio task. it calculates all day long and would never give the
    // thread back to the others.
    let thread = std::thread::Builder::new()
        .name("piramid-inference".to_string())
        .spawn(move || worker::run(driver, scheduler, context, receiver))
        .map_err(|error| InferenceError::Load(format!("inference thread: {error}")))?;
    Ok(RunningEngine {
        tokenizer,
        metrics,
        commands,
        thread,
        kv_blocks,
        reservations,
    })
}

/// The token ids that end a generation: the checkpoint's plus the chat template's eos_token.
pub fn eos_set(
    checkpoint: &[u32],
    eos_text: Option<&str>,
    tokenizer: &dyn Tokenizer,
) -> Result<HashSet<u32>, InferenceError> {
    let mut ids: HashSet<u32> = checkpoint.iter().copied().collect();
    if let Some(text) = eos_text {
        let id = tokenizer.token_id(text).ok_or_else(|| {
            InferenceError::Load(format!(
                "tokenizer_config.json eos_token {text} is not in the tokenizer vocabulary"
            ))
        })?;
        ids.insert(id);
    }
    if ids.is_empty() {
        return Err(InferenceError::Load(
            "the checkpoint names no end-of-sequence token".to_string(),
        ));
    }
    Ok(ids)
}

/// The GPU the model runs on. None on the cpu; a cuda device without an opened GPU is an error.
fn gpu_for_device<'a>(
    device: &str,
    gpu: Option<&'a GpuManager>,
) -> Result<Option<&'a GpuManager>, InferenceError> {
    if !device.starts_with("cuda:") {
        return Ok(None);
    }
    match gpu {
        Some(gpu) => Ok(Some(gpu)),
        None => Err(InferenceError::Unavailable(format!(
            "{device} needs the GPU the gpu profile opens at startup"
        ))),
    }
}

/// Reserve device memory for the weights at the precision they load at.
fn reserve_weights(
    gpu: &GpuManager,
    config: &InferenceConfig,
    spec: &ModelSpec,
) -> Result<Reservation, InferenceError> {
    let precision = weight_precision(config.dtype, spec.stored_precision, true);
    let bytes = spec.parameter_count() * precision.bytes() as u64;
    reserve(gpu, MemoryPool::Weights, bytes, "model weights")
}

/// Reserve bytes of a device memory pool; an error names what they were for.
fn reserve(
    gpu: &GpuManager,
    pool: MemoryPool,
    bytes: u64,
    purpose: &str,
) -> Result<Reservation, InferenceError> {
    gpu.budget()
        .reserve(pool, bytes)
        .map_err(|error| InferenceError::Load(format!("{purpose}: {error}")))
}

/// Pages of the key/value cache that fit its budget. A budget too small for one is an error.
fn cache_blocks(
    config: &InferenceConfig,
    layout: &KvLayout,
    gpu: Option<&GpuManager>,
) -> Result<usize, InferenceError> {
    let page_size = config.kv_cache.page_size;
    let budget_bytes = cache_budget_bytes(config, gpu)?;
    let blocks = layout.blocks_within(budget_bytes, page_size);
    if blocks == 0 {
        return Err(InferenceError::Load(format!(
            "a {budget_bytes} byte key/value budget holds no page of {page_size} tokens at {} bytes per token",
            layout.bytes_per_token()
        )));
    }
    Ok(blocks)
}

// gpu: a share of what is free now, but never more than our own budget says. cpu: no guessing,
// you have to write a number, because the ram also belongs to everything else on the machine.
/// Bytes the key/value cache may take.
fn cache_budget_bytes(
    config: &InferenceConfig,
    gpu: Option<&GpuManager>,
) -> Result<u64, InferenceError> {
    let max_bytes = config.kv_cache.max_bytes;
    let Some(gpu) = gpu else {
        return max_bytes.ok_or_else(|| {
            InferenceError::Load(
                "runtime.inference.kv_cache.max_bytes is required when the model runs on the cpu"
                    .to_string(),
            )
        });
    };
    let free_bytes = gpu
        .device()
        .available_memory_bytes()
        .map_err(|error| InferenceError::Load(format!("free device memory: {error}")))?;
    let share_bytes = (free_bytes as f64 * f64::from(config.kv_cache.device_fraction)) as u64;
    let budget_bytes = share_bytes.min(gpu.budget().available(MemoryPool::KvCache));
    Ok(max_bytes.map_or(budget_bytes, |max_bytes| max_bytes.min(budget_bytes)))
}

// run one fake token. the very first run on a gpu is slow because everything has to get ready, so
// let us pay for that and not the first user.
fn warm_up<M: DecoderModel>(driver: &mut Driver<M>) -> Result<(), InferenceError> {
    let batch = StepBatch {
        sequences: vec![StepSequence {
            tokens: vec![0],
            start: 0,
            write_slots: vec![0],
            context_slots: vec![0],
            logits: true,
        }],
    };
    let progress = [SequenceProgress {
        tokens: &[0],
        first_step: false,
        finished_chunk: None,
    }];
    driver.step(&batch, &progress)?;
    Ok(())
}

/// The limits the configuration puts on one batch.
fn scheduler_limits(config: &InferenceConfig) -> SchedulerLimits {
    let batching = &config.batching;
    SchedulerLimits {
        max_batch_size: batching.max_batch_size,
        max_queue_depth: batching.max_queue_depth,
        max_batched_tokens: batching.max_batched_tokens,
        continuous: batching.continuous,
        chunked_prefill: batching.chunked_prefill,
        prefill_chunk_tokens: batching.prefill_chunk_tokens,
        queue_timeout: batching.queue_timeout_ms.map(Duration::from_millis),
        max_sequence_length: config.max_sequence_length,
    }
}
