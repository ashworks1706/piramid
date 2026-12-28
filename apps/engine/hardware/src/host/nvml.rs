//! GPU readings from the NVIDIA Management Library, loaded from the driver at runtime.

// nvml is what nvidia-smi uses too. its loaded while running and not when building, so the same
// binary also starts on a machine without any nvidia driver.

use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use nvml_wrapper::{Device, Nvml};

use crate::host::reading::GpuReading;

/// A loaded NVIDIA Management Library.
#[derive(Debug)]
pub(crate) struct Library {
    nvml: Nvml,
}

impl Library {
    /// Loads the library, or returns the reason it did not load.
    pub(crate) fn load() -> Result<Self, String> {
        Nvml::init()
            .map(|nvml| Self { nvml })
            .map_err(|error| error.to_string())
    }

    /// One reading per device the library counts; an unopenable device gets every field absent.
    pub(crate) fn sample(&self) -> Result<Vec<GpuReading>, String> {
        let count = self
            .nvml
            .device_count()
            .map_err(|error| error.to_string())?;
        Ok((0..count)
            .map(|index| match self.nvml.device_by_index(index) {
                Ok(device) => read_device(index, &device),
                Err(error) => {
                    tracing::warn!(
                        target: "piramid::host",
                        index,
                        %error,
                        "GPU device could not be opened"
                    );
                    unmeasured_device(index)
                }
            })
            .collect())
    }
}

/// A device that is present but could not be read.
fn unmeasured_device(index: u32) -> GpuReading {
    GpuReading {
        index,
        name: None,
        memory_used_bytes: None,
        memory_total_bytes: None,
        utilization_percent: None,
        temperature_celsius: None,
    }
}

// some cards dont tell everything. so every value is asked alone, and one missing temperature
// doesnt cost us the rest.
/// Reads one device, leaving out each field the driver does not report.
fn read_device(index: u32, device: &Device<'_>) -> GpuReading {
    let memory = device.memory_info().ok();
    GpuReading {
        index,
        name: device.name().ok(),
        memory_used_bytes: memory.as_ref().map(|memory| memory.used),
        memory_total_bytes: memory
            .as_ref()
            .map(|memory| memory.total)
            .filter(|total| *total > 0),
        utilization_percent: device
            .utilization_rates()
            .ok()
            .map(|rates| rates.gpu as f32),
        temperature_celsius: device
            .temperature(TemperatureSensor::Gpu)
            .ok()
            .map(|celsius| celsius as f32),
    }
}
