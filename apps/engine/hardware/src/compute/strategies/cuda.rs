//! CUDA strategy: uploads query and candidates, runs the kernels on device, downloads the scores.

// the gpu has its own memory and cant see ours. so every call is a small trip:
// 1. reserve the bytes in the budget
// 2. copy query and rows over
// 3. run the kernel
// 4. copy the scores back
//
// steps 2 and 4 are the price. so its worth it for many rows, for one pair its a lot of travel
// for very little math.

use std::sync::OnceLock;

use crate::compute::error::{ComputeError, ComputeResult};
use crate::compute::kernels::{check_batch_shape, check_pair_shape, DistanceKernels};
use crate::compute::mode::ExecutionMode;
use crate::gpu::kernels::distance::{DistanceLaunch, DistanceModule};
use crate::gpu::{DeviceBudget, DeviceBuffer, GpuError, GpuManager, MemoryPool, Stream};

/// Device kernels on the first CUDA device.
#[derive(Debug, Default, Clone, Copy)]
pub struct CudaStrategy;

/// The compiled kernels and the device resources they run with.
struct InstalledGpu {
    module: DistanceModule,
    stream: Stream,
    budget: DeviceBudget,
}

// compiling the kernels takes time and we need the device only once. so it happens at startup and
// then it just sits here.
static INSTALLED_GPU: OnceLock<InstalledGpu> = OnceLock::new();

/// Serve the gpu mode from a manager's device and first stream, compiled at block_size threads.
pub fn install_gpu(manager: &GpuManager, block_size: u32) -> ComputeResult<()> {
    let stream = manager.streams().first().cloned().ok_or_else(|| {
        cuda_error(GpuError::Runtime(
            "the GPU manager opened no stream".to_string(),
        ))
    })?;
    let module = DistanceModule::compile(manager.device(), block_size).map_err(cuda_error)?;
    INSTALLED_GPU
        .set(InstalledGpu {
            module,
            stream,
            budget: manager.budget().clone(),
        })
        .map_err(|_| ComputeError::StrategyFailed {
            strategy: "cuda",
            message: "a GPU is already installed for this process".to_string(),
        })
}

/// The GPU [install_gpu] set up, or an error that says how to get one.
fn installed_gpu() -> ComputeResult<&'static InstalledGpu> {
    INSTALLED_GPU
        .get()
        .ok_or_else(|| ComputeError::StrategyUnavailable {
            strategy: "cuda",
            reason: "no GPU is installed; startup.hardware.profile gpu opens one at startup"
                .to_string(),
        })
}

/// Wraps a device error as a failure of this strategy.
fn cuda_error(error: GpuError) -> ComputeError {
    ComputeError::StrategyFailed {
        strategy: "cuda",
        message: error.to_string(),
    }
}

/// Which distance kernel to launch.
#[derive(Clone, Copy)]
enum DistanceKind {
    Cosine,
    Dot,
    Euclidean,
    EuclideanSquared,
}

/// Score every candidate row against the query on the device and copy the scores into out.
fn run_batch(
    kind: DistanceKind,
    query: &[f32],
    candidates: &[f32],
    dim: usize,
    out: &mut [f32],
) -> ComputeResult<()> {
    let rows = check_batch_shape(query, candidates, dim, out)?;
    if rows == 0 {
        return Ok(());
    }
    let gpu = installed_gpu()?;
    let bytes = ((query.len() + candidates.len() + rows) * std::mem::size_of::<f32>()) as u64;
    // the name starts with _ because we never use it, we only hold it. when the function ends its
    // dropped, and the bytes go back to the budget, also when something fails in the middle.
    let _held = gpu
        .budget
        .reserve(MemoryPool::Vectors, bytes)
        .map_err(cuda_error)?;
    let device = gpu.module.device();
    let stream = &gpu.stream;
    let query_gpu = DeviceBuffer::from_host(device, query, stream).map_err(cuda_error)?;
    let slab_gpu = DeviceBuffer::from_host(device, candidates, stream).map_err(cuda_error)?;
    let mut out_gpu = DeviceBuffer::<f32>::alloc(device, rows).map_err(cuda_error)?;
    let launch = DistanceLaunch {
        query: &query_gpu,
        candidates: &slab_gpu,
        out: &mut out_gpu,
        dim,
        rows,
    };
    match kind {
        DistanceKind::Cosine => {
            let query_norm_squared = query.iter().map(|x| x * x).sum();
            gpu.module.cosine_batch(launch, query_norm_squared, stream)
        }
        DistanceKind::Dot => gpu.module.dot_batch(launch, stream),
        DistanceKind::Euclidean => gpu.module.euclidean_batch(launch, stream),
        DistanceKind::EuclideanSquared => gpu.module.euclidean_squared_batch(launch, stream),
    }
    .map_err(cuda_error)?;
    out_gpu.copy_to_host(out, stream).map_err(cuda_error)
}

// one pair is just a batch with one row.
/// Score one pair on the device.
fn run_pair(kind: DistanceKind, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
    check_pair_shape(a, b)?;
    let mut out = [0.0f32];
    run_batch(kind, a, b, a.len(), &mut out).map(|()| out[0])
}

impl DistanceKernels for CudaStrategy {
    fn mode(&self) -> ExecutionMode {
        ExecutionMode::Gpu
    }

    fn name(&self) -> &'static str {
        "cuda"
    }

    fn is_available(&self) -> bool {
        installed_gpu().is_ok()
    }

    fn cosine(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        run_pair(DistanceKind::Cosine, a, b)
    }

    fn dot(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        run_pair(DistanceKind::Dot, a, b)
    }

    fn euclidean(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        run_pair(DistanceKind::Euclidean, a, b)
    }

    fn euclidean_squared(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        run_pair(DistanceKind::EuclideanSquared, a, b)
    }

    fn cosine_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        run_batch(DistanceKind::Cosine, query, candidates, dim, out)
    }

    fn dot_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        run_batch(DistanceKind::Dot, query, candidates, dim, out)
    }

    fn euclidean_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        run_batch(DistanceKind::Euclidean, query, candidates, dim, out)
    }
}
