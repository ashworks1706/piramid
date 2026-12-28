//! Device memory: [DeviceBuffer] holds vectors and weights that are uploaded once and reused.

use std::marker::PhantomData;

use crate::gpu::device::Device;
use crate::gpu::error::{GpuError, GpuResult};
use crate::gpu::stream::Stream;

// two kinds. owned: we allocated it, so we clean up. borrowed: candle owns it, we only look at it
// for a moment. if we freed that one, candle would work with memory that isnt there anymore.
/// A typed region of device memory; owned frees on drop, borrowed never does.
#[derive(Debug)]
pub struct DeviceBuffer<T> {
    device: Device,
    handle: DeviceAllocation,
    len: usize,
    owned: bool,
    _marker: PhantomData<T>,
}

/// Address and size of a region of device memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceAllocation {
    /// Device address, valid in the context of the device that holds it.
    pub ptr: u64,
    /// Region size in bytes.
    pub size_bytes: usize,
}

/// A plain numeric type with no padding for which every byte pattern is a valid value.
pub trait DeviceElement: Copy + Default + sealed::Sealed {}

// sealed = nobody outside can add their own type. we read the memory as raw bytes, and thats only
// fine for plain numbers. with a String or a bool this would go wrong.
mod sealed {
    /// Restricts [super::DeviceElement] to the primitive numeric types listed in this module.
    pub trait Sealed {}
}

macro_rules! device_elements {
    ($($t:ty),*) => {
        $(
            impl sealed::Sealed for $t {}
            impl DeviceElement for $t {}
        )*
    };
}

device_elements!(u8, i8, u16, i16, u32, i32, u64, i64, f32, f64);

impl<T: DeviceElement> DeviceBuffer<T> {
    /// Allocate the given number of elements on a device. The contents are unspecified.
    pub fn alloc(device: &Device, len: usize) -> GpuResult<Self> {
        let size_bytes = size_bytes_of::<T>(len)?;
        let handle = device.runtime().allocate(size_bytes)?;
        Ok(Self {
            device: device.clone(),
            handle,
            len,
            owned: true,
            _marker: PhantomData,
        })
    }

    /// Allocate and fill from a host slice in one step.
    pub fn from_host(device: &Device, src: &[T], stream: &Stream) -> GpuResult<Self> {
        let mut buffer = Self::alloc(device, src.len())?;
        buffer.copy_from_host(src, stream)?;
        Ok(buffer)
    }

    /// Name len elements of device memory at ptr, owned and kept alive by another runtime.
    pub fn borrowed(device: &Device, ptr: u64, len: usize) -> GpuResult<Self> {
        let size_bytes = size_bytes_of::<T>(len)?;
        Ok(Self {
            device: device.clone(),
            handle: DeviceAllocation { ptr, size_bytes },
            len,
            owned: false,
            _marker: PhantomData,
        })
    }

    /// Copy a host slice of exactly len elements into this buffer.
    pub fn copy_from_host(&mut self, src: &[T], stream: &Stream) -> GpuResult<()> {
        self.validate_len(src.len())?;
        self.device
            .runtime()
            .copy_to_device(&self.handle, as_bytes(src), stream.id())
    }

    /// Copy the contents of this buffer into a host slice of exactly len elements.
    pub fn copy_to_host(&self, dst: &mut [T], stream: &Stream) -> GpuResult<()> {
        self.validate_len(dst.len())?;
        self.device
            .runtime()
            .copy_to_host(&self.handle, as_bytes_mut(dst), stream.id())
    }

    /// Copy the contents of this buffer into a new host vector.
    pub fn to_host(&self, stream: &Stream) -> GpuResult<Vec<T>> {
        let mut out = vec![T::default(); self.len];
        self.copy_to_host(&mut out, stream)?;
        Ok(out)
    }

    fn validate_len(&self, host_len: usize) -> GpuResult<()> {
        if host_len == self.len {
            Ok(())
        } else {
            Err(GpuError::Transfer(format!(
                "host slice has {host_len} elements, device buffer has {}",
                self.len
            )))
        }
    }
}

impl<T> DeviceBuffer<T> {
    /// Number of elements.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the buffer holds no elements.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Device this buffer lives on.
    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Address and size, for kernel argument binding.
    pub fn handle(&self) -> &DeviceAllocation {
        &self.handle
    }
}

impl<T> Drop for DeviceBuffer<T> {
    fn drop(&mut self) {
        if self.owned {
            if let Err(error) = self.device.runtime().free(&self.handle) {
                tracing::warn!(target: "piramid::gpu", %error, "device free failed");
            }
        }
    }
}

/// Bytes that len elements take.
fn size_bytes_of<T>(len: usize) -> GpuResult<usize> {
    len.checked_mul(std::mem::size_of::<T>())
        .ok_or_else(|| GpuError::Allocation(format!("{len} elements overflow usize")))
}

/// Reinterpret a typed slice as bytes for transfer.
#[allow(unsafe_code)]
fn as_bytes<T: DeviceElement>(src: &[T]) -> &[u8] {
    // SAFETY: T has no padding and every byte of src is initialized, so this cast is valid.
    unsafe { std::slice::from_raw_parts(src.as_ptr().cast::<u8>(), std::mem::size_of_val(src)) }
}

/// Reinterpret a typed slice as mutable bytes for transfer.
#[allow(unsafe_code)]
fn as_bytes_mut<T: DeviceElement>(dst: &mut [T]) -> &mut [u8] {
    let size_bytes = std::mem::size_of_val(dst);
    // SAFETY: T allows any byte pattern and dst is exclusively borrowed for this length.
    unsafe { std::slice::from_raw_parts_mut(dst.as_mut_ptr().cast::<u8>(), size_bytes) }
}
