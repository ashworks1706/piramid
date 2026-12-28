//! End-to-end RAG benchmark: embed, search, prefill and decode per question, set by env vars.

// the question behind all of this: where does the time go when you do rag? so we ask the same
// questions in different setups (the "arms") and measure every step alone: embed, search, first
// token, writing.
//
// same model, same questions, temperature 0. only the way we find the passages is different, so a
// difference in the numbers has to come from there.

#[path = "rag_e2e/answer.rs"]
mod answer;
#[path = "rag_e2e/dataset.rs"]
mod dataset;
#[path = "rag_e2e/failure.rs"]
mod failure;
#[path = "rag_e2e/plan.rs"]
mod plan;
#[path = "rag_e2e/report.rs"]
mod report;
#[path = "rag_e2e/results.rs"]
mod results;
#[path = "rag_e2e/retrieval.rs"]
mod retrieval;
#[path = "rag_e2e/scoring.rs"]
mod scoring;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use answer::Answerer;
use failure::{Context, Failure};
use piramid_core::config::{HardwareConfig, InferenceConfig, SamplingConfig};
use piramid_hardware::gpu::GpuManager;
use piramid_model::embeddings::create_embedder;
use piramid_model::fusion::NoopRetrievalHook;
use piramid_model::inference::InferenceManager;
use plan::Plan;
use results::Results;
use retrieval::{embed_passages, Source};

fn main() -> Result<(), Failure> {
    let plan = Plan::from_lookup(read_variable, default_results_path())?;
    plan.check_arms(cfg!(feature = "gpu-cuda"))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("start the async runtime")?;
    let results = runtime.block_on(run(&plan))?;
    results.write(&plan.out)?;
    print_table(&plan.out, &results.table_markdown);
    Ok(())
}

fn read_variable(name: &str) -> Result<Option<String>, String> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{name} is not valid UTF-8")),
    }
}

fn default_results_path() -> PathBuf {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let dir = scratch.parent().unwrap_or(Path::new(""));
    dir.join("rag_e2e.json")
}

#[allow(
    clippy::print_stdout,
    reason = "the benchmark reports its table on stdout"
)]
fn print_table(path: &Path, table: &str) {
    println!("{table}\nresults written to {}", path.display());
}

async fn run(plan: &Plan) -> Result<Results, Failure> {
    let contents = std::fs::read_to_string(&plan.dataset)
        .context(&format!("read {}", plan.dataset.display()))?;
    let questions = dataset::parse(&contents, plan.questions)?;
    let embedder = create_embedder(&plan.embedding).context("build the embedder")?;
    let passages = embed_passages(embedder.as_ref(), &questions).await?;

    let gpu = open_gpu(plan)?;
    let model = InferenceManager::load(
        &inference_config(plan),
        &HardwareConfig::default(),
        gpu.as_ref(),
        Arc::new(NoopRetrievalHook),
    )
    .context("load the model")?;
    let answerer = Answerer {
        model: &model,
        embedder: embedder.as_ref(),
        sampling: SamplingConfig {
            // no dice, otherwise one arm could just be lucky.
            temperature: 0.0,
            max_new_tokens: plan.max_new_tokens,
            ..SamplingConfig::default()
        },
        k: plan.k,
    };

    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rag_e2e");
    let mut records = Vec::new();
    for arm in &plan.arms {
        let source = Source::open(*arm, plan, &scratch, &passages).await?;
        // the first runs are always slow because everything is cold. so do them, but dont write
        // them down.
        for question in questions.iter().take(plan.warmup) {
            answerer.answer(*arm, source.as_ref(), question).await?;
        }
        for question in &questions {
            records.push(answerer.answer(*arm, source.as_ref(), question).await?);
        }
    }
    let model_info = model.info();
    model.shutdown();

    Ok(Results::new(
        plan,
        model_info,
        questions.len(),
        passages.len(),
        records,
    ))
}

/// Threads per block of the GPU distance kernel.
#[cfg(feature = "gpu-cuda")]
const DISTANCE_BLOCK_SIZE: u32 = 256;

/// Open the device the model or the device arm runs on, and serve the gpu execution mode from it.
#[cfg(feature = "gpu-cuda")]
fn open_gpu(plan: &Plan) -> Result<Option<GpuManager>, Failure> {
    use piramid_hardware::gpu::BudgetSettings;

    let model_ordinal = plan.device.strip_prefix("cuda:");
    if model_ordinal.is_none() && !plan.arms.contains(&plan::Arm::BeforePrefillDevice) {
        return Ok(None);
    }
    let ordinal = model_ordinal
        .ok_or_else(|| {
            Failure("before-prefill-device needs PIRAMID_BENCH_DEVICE set to cuda:N".to_string())
        })?
        .parse::<usize>()
        .context("parse PIRAMID_BENCH_DEVICE")?;
    let budget = BudgetSettings {
        limit_bytes: None,
        reserve_bytes: 0,
        shares: None,
    };
    let manager = GpuManager::open(ordinal, budget, 1).context("open the GPU")?;
    piramid_hardware::compute::strategies::install_gpu(&manager, DISTANCE_BLOCK_SIZE)
        .context("install the GPU for search")?;
    Ok(Some(manager))
}

/// Without a GPU backend no device is opened; a cuda model device fails at load.
#[cfg(not(feature = "gpu-cuda"))]
fn open_gpu(_plan: &Plan) -> Result<Option<GpuManager>, Failure> {
    Ok(None)
}

fn inference_config(plan: &Plan) -> InferenceConfig {
    let mut config = InferenceConfig {
        enabled: true,
        model_path: Some(plan.model.display().to_string()),
        device: Some(plan.device.clone()),
        ..InferenceConfig::default()
    };
    config.kv_cache.max_bytes = Some(plan.kv_cache_bytes);
    config.kv_cache.prefix_sharing = false;
    config.batching.max_batch_size = 1;
    config
}
