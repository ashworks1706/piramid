//! Device runtime: contexts, memory, streams, and compiled kernels, shared by compute and inference.

// how the pieces fit together:
// device -> the gpu itself
// buffer -> a piece of its memory
// stream -> a waiting line of work
// module -> compiled kernels, so the code that runs there
// budget -> who may use how much memory
//
// the rest of the code only sees these words. that its cuda below is a secret of backends/.
pub mod backends;
pub mod budget;
pub mod buffer;
pub mod device;
pub mod error;
pub mod kernels;
pub mod manager;
pub mod module;
pub mod stream;

pub use budget::{BudgetSettings, DeviceBudget, MemoryPool, PoolShares, PoolUsage, Reservation};
pub use buffer::{DeviceAllocation, DeviceBuffer, DeviceElement};
pub use device::{Device, DeviceCapabilities, DeviceRuntime};
pub use error::{GpuError, GpuResult};
pub use manager::GpuManager;
pub use module::{KernelArg, KernelModule, LaunchConfig};
pub use stream::{Stream, DEFAULT_STREAM, PER_THREAD_STREAM};
