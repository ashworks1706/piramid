//! The results file: what was run, on which machine, and what it measured.

use std::path::{Path, PathBuf};

use piramid_hardware::host::GpuSampler;
use piramid_model::inference::manager::ModelInfo;
use serde::Serialize;
use sysinfo::{CpuRefreshKind, RefreshKind, System};

use super::failure::{Context, Failure};
use super::plan::{Arm, Plan};
use super::report::{self, ArmSummary, Record};

/// Everything a run writes.
#[derive(Serialize)]
pub struct Results {
    pub config: ConfigRecord,
    pub hardware: HardwareRecord,
    pub model: ModelRecord,
    pub arms: Vec<ArmSummary>,
    pub table_markdown: String,
    pub records: Vec<Record>,
}

/// The settings of a run, without credentials.
#[derive(Serialize)]
pub struct ConfigRecord {
    pub model: PathBuf,
    pub dataset: PathBuf,
    pub device: String,
    pub embedding_provider: String,
    pub embedding_model: String,
    pub embedding_base_url: Option<String>,
    pub questions: usize,
    pub passages: usize,
    pub k: usize,
    pub arms: Vec<Arm>,
    pub search_url: Option<String>,
    pub max_new_tokens: usize,
    pub kv_cache_bytes: u64,
    pub warmup: usize,
    pub sampling: &'static str,
}

/// The machine a run measured.
#[derive(Serialize)]
pub struct HardwareRecord {
    pub cpu: Option<String>,
    pub logical_cpus: usize,
    pub gpus: Vec<GpuRecord>,
}

/// One GPU the driver enumerates.
#[derive(Serialize)]
pub struct GpuRecord {
    pub index: u32,
    pub name: Option<String>,
}

/// The model a run loaded.
#[derive(Serialize)]
pub struct ModelRecord {
    pub name: String,
    pub architecture: &'static str,
    pub device: String,
}

impl Results {
    /// The results of a finished run.
    pub fn new(
        plan: &Plan,
        model: ModelInfo,
        question_count: usize,
        passage_count: usize,
        records: Vec<Record>,
    ) -> Self {
        let arms: Vec<ArmSummary> = plan
            .arms
            .iter()
            .map(|arm| report::summarize(arm.as_str(), &records))
            .collect();
        Self {
            config: ConfigRecord::new(plan, question_count, passage_count),
            hardware: HardwareRecord::measure(),
            model: ModelRecord {
                name: model.name,
                architecture: model.architecture,
                device: model.device,
            },
            table_markdown: report::markdown_table(&arms, plan.k),
            arms,
            records,
        }
    }

    /// Writes the results as JSON, creating the directory of path.
    pub fn write(&self, path: &Path) -> Result<(), Failure> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).context(&format!("create {}", dir.display()))?;
        }
        let json = serde_json::to_string_pretty(self).context("serialize the results")?;
        std::fs::write(path, json).context(&format!("write {}", path.display()))
    }
}

impl ConfigRecord {
    fn new(plan: &Plan, question_count: usize, passage_count: usize) -> Self {
        Self {
            model: plan.model.clone(),
            dataset: plan.dataset.clone(),
            device: plan.device.clone(),
            embedding_provider: plan.embedding.provider.to_string(),
            embedding_model: plan.embedding.model.clone(),
            embedding_base_url: plan.embedding.base_url.clone(),
            questions: question_count,
            passages: passage_count,
            k: plan.k,
            arms: plan.arms.clone(),
            search_url: plan.search_url.clone(),
            max_new_tokens: plan.max_new_tokens,
            kv_cache_bytes: plan.kv_cache_bytes,
            warmup: plan.warmup,
            sampling: "greedy",
        }
    }
}

impl HardwareRecord {
    fn measure() -> Self {
        let system =
            System::new_with_specifics(RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()));
        let cpu_brand = system.cpus().first().map(|cpu| cpu.brand().trim());
        let gpus = GpuSampler::new().sample();
        Self {
            cpu: cpu_brand
                .filter(|brand| !brand.is_empty())
                .map(str::to_owned),
            logical_cpus: system.cpus().len(),
            gpus: gpus
                .into_iter()
                .map(|gpu| GpuRecord {
                    index: gpu.index,
                    name: gpu.name,
                })
                .collect(),
        }
    }
}
