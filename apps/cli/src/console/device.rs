//! Device view state: host, GPU, memory budget and generation readings, and handing off a monitor.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Instant;

use super::client::{GpuBudget, GpuMetrics, HostMetrics, InferenceMetrics, Metrics};

/// How many refreshes the graphs keep.
const HISTORY: usize = 240;

/// Consecutive points of one reading, as seconds before now against value.
pub type Run = Vec<(f64, f64)>;

/// One refresh of the machine readings.
#[derive(Debug, Clone)]
pub struct Sample {
    /// When the refresh landed.
    pub at: Instant,
    /// What the server reported. None for a refresh that failed.
    pub host: Option<HostMetrics>,
    /// One entry per GPU the server measured. Empty for a refresh that failed or measured none.
    pub gpus: Vec<GpuMetrics>,
    /// The device memory budget. None for a refresh that failed or a server with no GPU open.
    pub budget: Option<GpuBudget>,
    /// Generation readings. None for a refresh that failed or a server with no model loaded.
    pub inference: Option<InferenceMetrics>,
}

impl Sample {
    /// A refresh that brought nothing.
    pub fn unmeasured(at: Instant) -> Self {
        Self {
            at,
            host: None,
            gpus: Vec::new(),
            budget: None,
            inference: None,
        }
    }

    /// The machine readings in a metrics response.
    pub fn from_metrics(at: Instant, metrics: &Metrics) -> Self {
        Self {
            at,
            host: Some(metrics.host),
            gpus: metrics.gpus.clone(),
            budget: metrics.gpu_budget.clone(),
            inference: metrics.inference.clone(),
        }
    }

    /// The readings of the GPU at index, if it was measured.
    fn gpu(&self, index: u32) -> Option<&GpuMetrics> {
        self.gpus.iter().find(|gpu| gpu.index == index)
    }
}

/// A process monitor the terminal can be handed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Monitor {
    /// htop, for processors, memory and processes.
    Htop,
    /// nvtop, for GPUs.
    Nvtop,
}

impl Monitor {
    /// The executable name looked up on PATH.
    pub fn program(self) -> &'static str {
        match self {
            Self::Htop => "htop",
            Self::Nvtop => "nvtop",
        }
    }
}

/// Device view state.
#[derive(Debug)]
pub struct DeviceView {
    /// Refreshes in arrival order, oldest first.
    pub samples: VecDeque<Sample>,
    base_url: String,
    local: bool,
}

impl DeviceView {
    /// A device view of the server at base_url.
    pub fn new(base_url: &str) -> Self {
        Self {
            samples: VecDeque::with_capacity(HISTORY),
            base_url: base_url.to_owned(),
            local: is_loopback(base_url),
        }
    }

    /// Whether the server watched is on this machine.
    pub fn local(&self) -> bool {
        self.local
    }

    /// Appends one refresh, dropping the oldest once the history is full.
    pub fn record(&mut self, sample: Sample) {
        if self.samples.len() == HISTORY {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// The readings of the newest refresh, if it has any.
    pub fn latest(&self) -> Option<&HostMetrics> {
        self.samples.back().and_then(|sample| sample.host.as_ref())
    }

    /// The readings of the GPU at index in the newest refresh, if it has any.
    pub fn latest_gpu(&self, index: u32) -> Option<&GpuMetrics> {
        self.samples.back().and_then(|sample| sample.gpu(index))
    }

    /// The device memory budget of the newest refresh, if it has one.
    pub fn latest_budget(&self) -> Option<&GpuBudget> {
        self.samples
            .back()
            .and_then(|sample| sample.budget.as_ref())
    }

    /// The generation readings of the newest refresh, if it has any.
    pub fn latest_inference(&self) -> Option<&InferenceMetrics> {
        self.samples
            .back()
            .and_then(|sample| sample.inference.as_ref())
    }

    /// The index of every GPU any refresh in the history reported, in ascending order.
    pub fn gpu_indices(&self) -> Vec<u32> {
        let mut indices: Vec<u32> = self
            .samples
            .iter()
            .flat_map(|sample| sample.gpus.iter().map(|gpu| gpu.index))
            .collect();
        indices.sort_unstable();
        indices.dedup();
        indices
    }

    /// Runs of consecutive host readings as points of seconds before now against value.
    pub fn series(&self, now: Instant, read: impl Fn(&HostMetrics) -> Option<f64>) -> Vec<Run> {
        self.runs(now, |sample| sample.host.as_ref().and_then(&read))
    }

    /// Runs of consecutive readings of the GPU at index, as points of seconds before now vs value.
    pub fn gpu_series(
        &self,
        now: Instant,
        index: u32,
        read: impl Fn(&GpuMetrics) -> Option<f64>,
    ) -> Vec<Run> {
        self.runs(now, |sample| sample.gpu(index).and_then(&read))
    }

    /// Runs of consecutive generation readings as points of seconds before now against value.
    pub fn inference_series(
        &self,
        now: Instant,
        read: impl Fn(&InferenceMetrics) -> Option<f64>,
    ) -> Vec<Run> {
        self.runs(now, |sample| sample.inference.as_ref().and_then(&read))
    }

    // why several runs and not one line? if the server was gone for a minute, one line would just
    // draw straight over it, like nothing happened. so cut it there and leave a hole.
    /// Runs of consecutive values read from each refresh, split wherever read gives None.
    fn runs(&self, now: Instant, read: impl Fn(&Sample) -> Option<f64>) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        let mut current_run: Run = Vec::new();
        for sample in &self.samples {
            match read(sample) {
                Some(value) => {
                    let age_secs = now.saturating_duration_since(sample.at).as_secs_f64();
                    current_run.push((-age_secs, value));
                }
                None => runs.push(std::mem::take(&mut current_run)),
            }
        }
        runs.push(current_run);
        // two holes in a row leave an empty run between them.
        runs.retain(|run| !run.is_empty());
        runs
    }

    // htop shows this machine. if the server is on another one, you would look at the wrong
    // numbers and not notice. so better say no.
    /// The executable to hand the terminal to, or why the console cannot, searching path.
    pub fn handoff(&self, monitor: Monitor, path: Option<&OsStr>) -> Result<PathBuf, String> {
        let program = monitor.program();
        if !self.local {
            return Err(format!(
                "{program} shows this machine, and the console watches {}",
                self.base_url
            ));
        }
        find_program(program, path)
            .ok_or_else(|| format!("{program} is not installed: not found on PATH"))
    }
}

// urls can look like http://user@[::1]:6333/path, so peel it: scheme away, path away, user away,
// brackets or port away.
/// Whether the host of base_url is a loopback name or address.
pub fn is_loopback(base_url: &str) -> bool {
    let after_scheme = base_url
        .split_once("://")
        .map_or(base_url, |(_, after_scheme)| after_scheme);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match host_port.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => host_port.split(':').next().unwrap_or_default(),
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// The first executable file named program in the directories of path.
pub fn find_program(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(candidate: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(candidate)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(candidate: &std::path::Path) -> bool {
    candidate.is_file()
}
