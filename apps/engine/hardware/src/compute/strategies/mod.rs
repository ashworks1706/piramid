//! Strategy registry: one file per strategy, one arm in [for_mode].

#[cfg(feature = "gpu-cuda")]
mod cuda;
mod parallel;
mod rows;
mod scalar;
mod simd;

#[cfg(feature = "gpu-cuda")]
pub use cuda::{install_gpu, CudaStrategy};
pub use parallel::ParallelStrategy;
pub use scalar::ScalarStrategy;
pub use simd::SimdStrategy;

use crate::compute::error::{ComputeError, ComputeResult};
use crate::compute::kernels::DistanceKernels;
use crate::compute::mode::ExecutionMode;

// they hold no data, so one of each for the whole program is enough and nobody has to pass them
// around in an Arc.
static SCALAR: ScalarStrategy = ScalarStrategy;
static SIMD: SimdStrategy = SimdStrategy;
static PARALLEL: ParallelStrategy = ParallelStrategy;
#[cfg(feature = "gpu-cuda")]
static CUDA: CudaStrategy = CudaStrategy;

/// Every strategy compiled into this build, available or not.
pub fn all() -> Vec<&'static dyn DistanceKernels> {
    vec![
        &SCALAR,
        &SIMD,
        &PARALLEL,
        #[cfg(feature = "gpu-cuda")]
        &CUDA,
    ]
}

/// Whether this build can serve a mode: a CPU mode on its target, or gpu with a backend built in.
pub fn compiled(mode: ExecutionMode) -> ComputeResult<()> {
    match mode.resolve() {
        ExecutionMode::Gpu => {
            if cfg!(feature = "gpu-cuda") {
                Ok(())
            } else {
                Err(no_gpu_backend())
            }
        }
        _ => for_mode(mode).map(|_| ()),
    }
}

// the easy thing would be: no gpu? ok take the cpu. but then you run a benchmark, write "gpu: 40
// ms" in your notes, and it was the cpu the whole time. so rather an error.
/// The strategy serving a mode, resolving Auto first; an unavailable strategy is an error.
pub fn for_mode(mode: ExecutionMode) -> ComputeResult<&'static dyn DistanceKernels> {
    let strategy: &'static dyn DistanceKernels = match mode.resolve() {
        ExecutionMode::Scalar | ExecutionMode::Auto => &SCALAR,
        ExecutionMode::Simd => &SIMD,
        ExecutionMode::Parallel => &PARALLEL,
        #[cfg(feature = "gpu-cuda")]
        ExecutionMode::Gpu => &CUDA,
        #[cfg(not(feature = "gpu-cuda"))]
        ExecutionMode::Gpu => return Err(no_gpu_backend()),
    };

    if strategy.is_available() {
        Ok(strategy)
    } else {
        Err(ComputeError::StrategyUnavailable {
            strategy: strategy.name(),
            reason: "not available on this machine".to_string(),
        })
    }
}

/// The error for the gpu mode in a build with no GPU backend.
fn no_gpu_backend() -> ComputeError {
    ComputeError::StrategyUnavailable {
        strategy: "gpu",
        reason: "no GPU backend compiled in; rebuild with the gpu-cuda feature".to_string(),
    }
}
