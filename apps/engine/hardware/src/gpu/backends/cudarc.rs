//! NVIDIA CUDA backend on cudarc, compiled only under gpu-cuda; cudarc types never leave this file.

use std::collections::HashMap;
use std::sync::Arc;

use cudarc::driver::{result, CudaContext, CudaFunction, CudaStream, PushKernelArg};
use cudarc::nvrtc::{compile_ptx_with_opts, CompileOptions};
use parking_lot::RwLock;

use crate::gpu::buffer::DeviceAllocation;
use crate::gpu::device::{Device, DeviceCapabilities, DeviceRuntime};
use crate::gpu::error::{GpuError, GpuResult};
use crate::gpu::module::{KernelArg, LaunchConfig};

/// CUDA device runtime over the primary context of one device.
#[derive(Debug)]
pub struct CudaRuntime {
    capabilities: DeviceCapabilities,
    context: Arc<CudaContext>,
    streams: RwLock<Vec<Arc<CudaStream>>>,
    modules: RwLock<Vec<HashMap<&'static str, CudaFunction>>>,
}

// primary context = the one context per gpu that every library in this process can share. candle
// uses it too. thats why a memory address from candle also works here.
/// Open the device at an ordinal, retaining its primary context.
pub fn open(ordinal: usize) -> GpuResult<Device> {
    let context = CudaContext::new(ordinal).map_err(|error| unavailable_error(ordinal, &error))?;
    let name = context.name().map_err(runtime_error)?;
    let (major, minor) = context.compute_capability().map_err(runtime_error)?;
    let total = context.total_mem().map_err(runtime_error)?;
    let capabilities = DeviceCapabilities {
        name,
        ordinal,
        compute_capability: (
            u32::try_from(major).map_err(runtime_error)?,
            u32::try_from(minor).map_err(runtime_error)?,
        ),
        total_memory_bytes: total as u64,
    };
    // the order matters: index 0 and 1 are DEFAULT_STREAM and PER_THREAD_STREAM from stream.rs.
    let streams = vec![context.default_stream(), context.per_thread_stream()];
    Ok(Device::new(Arc::new(CudaRuntime {
        capabilities,
        context,
        streams: RwLock::new(streams),
        modules: RwLock::new(Vec::new()),
    })))
}

/// The device could not be opened at all.
fn unavailable_error(ordinal: usize, error: &dyn std::fmt::Display) -> GpuError {
    GpuError::Unavailable(format!(
        "CUDA device {ordinal} could not be opened: {error}"
    ))
}

/// The driver refused something on a device that is open.
fn runtime_error(error: impl std::fmt::Display) -> GpuError {
    GpuError::Runtime(error.to_string())
}

impl CudaRuntime {
    fn stream(&self, id: u64) -> GpuResult<Arc<CudaStream>> {
        usize::try_from(id)
            .ok()
            .and_then(|index| self.streams.read().get(index).cloned())
            .ok_or_else(|| GpuError::Runtime(format!("no stream with id {id}")))
    }

    // cuda remembers per cpu thread which gpu it talks to. a request can land on any thread, so
    // say it again before every call.
    fn bind(&self) -> GpuResult<()> {
        self.context.bind_to_thread().map_err(runtime_error)
    }
}

impl DeviceRuntime for CudaRuntime {
    fn name(&self) -> &'static str {
        "cudarc"
    }

    fn capabilities(&self) -> &DeviceCapabilities {
        &self.capabilities
    }

    fn available_memory_bytes(&self) -> GpuResult<u64> {
        let (free, _total) = self.context.mem_get_info().map_err(runtime_error)?;
        Ok(free as u64)
    }

    fn synchronize(&self) -> GpuResult<()> {
        self.context.synchronize().map_err(runtime_error)
    }

    #[allow(unsafe_code)]
    fn allocate(&self, size_bytes: usize) -> GpuResult<DeviceAllocation> {
        self.bind()?;
        if size_bytes == 0 {
            return Ok(DeviceAllocation { ptr: 0, size_bytes });
        }
        // SAFETY: the context is bound to this thread and free releases the returned address later.
        let ptr = unsafe { result::malloc_sync(size_bytes) }
            .map_err(|error| GpuError::Allocation(format!("{size_bytes} bytes: {error}")))?;
        Ok(DeviceAllocation { ptr, size_bytes })
    }

    #[allow(unsafe_code)]
    fn free(&self, allocation: &DeviceAllocation) -> GpuResult<()> {
        if allocation.ptr == 0 {
            return Ok(());
        }
        self.bind()?;
        // work is only queued, so maybe a kernel is still using this memory right now. wait for
        // it, then free.
        self.synchronize()?;
        // SAFETY: the address came from allocate on this context and every stream is done with it.
        unsafe { result::free_sync(allocation.ptr) }.map_err(runtime_error)
    }

    #[allow(unsafe_code)]
    fn copy_to_device(&self, dst: &DeviceAllocation, src: &[u8], stream: u64) -> GpuResult<()> {
        if src.len() > dst.size_bytes {
            return Err(GpuError::Transfer(format!(
                "{} host bytes do not fit a {} byte allocation",
                src.len(),
                dst.size_bytes
            )));
        }
        if src.is_empty() {
            return Ok(());
        }
        let stream = self.stream(stream)?;
        self.bind()?;
        // SAFETY: dst is a live device region of at least src.len() bytes on this context.
        unsafe { result::memcpy_htod_async(dst.ptr, src, stream.cu_stream()) }
            .map_err(|error| GpuError::Transfer(error.to_string()))?;
        stream.synchronize().map_err(runtime_error)
    }

    #[allow(unsafe_code)]
    fn copy_to_host(&self, src: &DeviceAllocation, dst: &mut [u8], stream: u64) -> GpuResult<()> {
        if dst.len() > src.size_bytes {
            return Err(GpuError::Transfer(format!(
                "{} host bytes exceed a {} byte allocation",
                dst.len(),
                src.size_bytes
            )));
        }
        if dst.is_empty() {
            return Ok(());
        }
        let stream = self.stream(stream)?;
        self.bind()?;
        // SAFETY: src is a live device region of at least dst.len() bytes on this context.
        unsafe { result::memcpy_dtoh_async(dst, src.ptr, stream.cu_stream()) }
            .map_err(|error| GpuError::Transfer(error.to_string()))?;
        stream.synchronize().map_err(runtime_error)
    }

    fn create_stream(&self) -> GpuResult<u64> {
        let stream = self.context.new_stream().map_err(runtime_error)?;
        let mut streams = self.streams.write();
        streams.push(stream);
        Ok((streams.len() - 1) as u64)
    }

    fn synchronize_stream(&self, stream: u64) -> GpuResult<()> {
        let stream = self.stream(stream)?;
        self.bind()?;
        stream.synchronize().map_err(runtime_error)
    }

    fn compile_module(&self, source: &str, functions: &[&'static str]) -> GpuResult<u64> {
        let options = CompileOptions {
            arch: None,
            ..Default::default()
        };
        let ptx = compile_ptx_with_opts(source, options)
            .map_err(|error| GpuError::ModuleLoad(format!("nvrtc: {error}")))?;
        self.bind()?;
        let module = self
            .context
            .load_module(ptx)
            .map_err(|error| GpuError::ModuleLoad(error.to_string()))?;
        let mut loaded_functions = HashMap::with_capacity(functions.len());
        for &function in functions {
            let loaded_function = module
                .load_function(function)
                .map_err(|error| GpuError::ModuleLoad(format!("{function}: {error}")))?;
            loaded_functions.insert(function, loaded_function);
        }
        let mut modules = self.modules.write();
        modules.push(loaded_functions);
        Ok((modules.len() - 1) as u64)
    }

    #[allow(unsafe_code)]
    fn launch(
        &self,
        module: u64,
        function: &'static str,
        config: LaunchConfig,
        stream: u64,
        args: &[KernelArg],
    ) -> GpuResult<()> {
        let stream = self.stream(stream)?;
        let modules = self.modules.read();
        let loaded_function = usize::try_from(module)
            .ok()
            .and_then(|index| modules.get(index))
            .and_then(|functions| functions.get(function))
            .ok_or_else(|| {
                GpuError::Launch(format!("no function {function} in module {module}"))
            })?;

        self.bind()?;
        let mut builder = stream.launch_builder(loaded_function);
        for arg in args {
            match arg {
                KernelArg::Pointer(value) | KernelArg::U64(value) => builder.arg(value),
                KernelArg::U32(value) => builder.arg(value),
                KernelArg::I32(value) => builder.arg(value),
                KernelArg::F32(value) => builder.arg(value),
            };
        }
        let config = cudarc::driver::LaunchConfig {
            grid_dim: config.grid,
            block_dim: config.block,
            shared_mem_bytes: config.shared_memory_bytes,
        };
        // SAFETY: loaded_function comes from a module on this context; pointer args name live device memory.
        unsafe { builder.launch(config) }
            .map(|_| ())
            .map_err(|error| GpuError::Launch(format!("{function}: {error}")))
    }
}
