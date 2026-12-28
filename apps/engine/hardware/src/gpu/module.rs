//! Compiled kernel modules, launch geometry and bound kernel arguments.

use crate::gpu::buffer::DeviceBuffer;
use crate::gpu::device::Device;
use crate::gpu::error::{GpuError, GpuResult};
use crate::gpu::stream::Stream;

// cuda words: a thread does one row, a block is a group of threads, the grid is all the blocks.
// so 1000 rows with block 256 -> 4 blocks = 1024 threads, and the last 24 see that there is no
// row for them and stop.
/// Grid and block geometry for a single kernel launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchConfig {
    /// Blocks per grid, in x, y and z.
    pub grid: (u32, u32, u32),
    /// Threads per block, in x, y and z.
    pub block: (u32, u32, u32),
    /// Dynamically allocated shared memory per block, in bytes.
    pub shared_memory_bytes: u32,
}

impl LaunchConfig {
    /// One-dimensional geometry covering count elements at the given threads per block.
    pub fn for_elements(count: usize, block_size: u32) -> GpuResult<Self> {
        if block_size == 0 {
            return Err(GpuError::Launch("block size is zero".to_string()));
        }
        let blocks = count.div_ceil(block_size as usize).max(1);
        let blocks = u32::try_from(blocks).map_err(|error| {
            GpuError::Launch(format!(
                "{count} elements at block size {block_size} exceed the grid: {error}"
            ))
        })?;
        Ok(Self {
            grid: (blocks, 1, 1),
            block: (block_size, 1, 1),
            shared_memory_bytes: 0,
        })
    }
}

/// One argument bound to a kernel launch, in declaration order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KernelArg {
    /// A device pointer.
    Pointer(u64),
    /// A 32-bit unsigned integer.
    U32(u32),
    /// A 32-bit signed integer.
    I32(i32),
    /// A 64-bit unsigned integer.
    U64(u64),
    /// A 32-bit float.
    F32(f32),
}

impl KernelArg {
    /// The device pointer of a buffer.
    pub fn buffer<T>(buffer: &DeviceBuffer<T>) -> Self {
        Self::Pointer(buffer.handle().ptr)
    }
}

/// A compiled device module, loaded once and reused across launches.
#[derive(Debug)]
pub struct KernelModule {
    device: Device,
    name: &'static str,
    id: u64,
}

impl KernelModule {
    /// Compile kernel source and load the named functions from it.
    pub fn compile(
        device: &Device,
        name: &'static str,
        source: &str,
        functions: &[&'static str],
    ) -> GpuResult<Self> {
        let id = device.runtime().compile_module(source, functions)?;
        Ok(Self {
            device: device.clone(),
            name,
            id,
        })
    }

    /// Queue one launch of a function from this module on a stream.
    pub fn launch(
        &self,
        function: &'static str,
        config: LaunchConfig,
        stream: &Stream,
        args: &[KernelArg],
    ) -> GpuResult<()> {
        self.device
            .runtime()
            .launch(self.id, function, config, stream.id(), args)
    }

    /// Module name, as used in logs and error messages.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Device this module is loaded on.
    pub fn device(&self) -> &Device {
        &self.device
    }
}
