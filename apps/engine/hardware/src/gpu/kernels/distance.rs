//! Batched distance kernels: one query against a slab of candidates, plus top-k selection.

use crate::gpu::buffer::DeviceBuffer;
use crate::gpu::device::Device;
use crate::gpu::error::{GpuError, GpuResult};
use crate::gpu::module::{KernelArg, KernelModule, LaunchConfig};
use crate::gpu::stream::Stream;

/// Largest k the device selection serves.
pub const MAX_TOP_K: usize = 1024;

/// Scores each selection thread scans.
const SELECT_CHUNK: usize = 8192;

const SOURCE: &str = include_str!("distance.cu");

const FUNCTIONS: [&str; 5] = [
    "cosine_rows",
    "dot_rows",
    "euclidean_rows",
    "euclidean_squared_rows",
    "select_top_k",
];

/// Arguments for one batched distance launch. The buffers are borrowed, not owned.
#[derive(Debug)]
pub struct DistanceLaunch<'a> {
    /// Query vector, dim elements.
    pub query: &'a DeviceBuffer<f32>,
    /// Candidate slab, row-major, rows times dim elements.
    pub candidates: &'a DeviceBuffer<f32>,
    /// Output scores, one per row.
    pub out: &'a mut DeviceBuffer<f32>,
    /// Vector dimensionality.
    pub dim: usize,
    /// Number of candidate rows.
    pub rows: usize,
}

impl DistanceLaunch<'_> {
    /// Check that every buffer has the length dim and rows promise.
    fn validate(&self) -> GpuResult<()> {
        if self.dim == 0 {
            return Err(GpuError::Launch("dim is zero".to_string()));
        }
        validate_len("query", self.query.len(), self.dim)?;
        validate_len(
            "candidates",
            self.candidates.len(),
            self.rows.saturating_mul(self.dim),
        )?;
        validate_len("out", self.out.len(), self.rows)
    }
}

fn validate_len(name: &str, len: usize, expected: usize) -> GpuResult<()> {
    if len == expected {
        Ok(())
    } else {
        Err(GpuError::Launch(format!(
            "{name} holds {len} elements, expected {expected}"
        )))
    }
}

/// A count as a kernel argument. The kernels count in 32 bits, so a bigger one is refused.
fn count_arg(count: usize) -> GpuResult<KernelArg> {
    u32::try_from(count)
        .map(KernelArg::U32)
        .map_err(|error| GpuError::Launch(error.to_string()))
}

/// The k best rows of a scored batch, highest score first, held on the device.
#[derive(Debug)]
pub struct DeviceTopK {
    /// Scores, k elements, descending. Slots past the row count hold f32::MIN.
    pub scores: DeviceBuffer<f32>,
    /// Row indices matching scores. Slots past the row count hold u32::MAX.
    pub indices: DeviceBuffer<u32>,
}

/// The distance kernel module compiled for one device.
#[derive(Debug)]
pub struct DistanceModule {
    module: KernelModule,
    block_size: u32,
}

impl DistanceModule {
    /// Compile the distance kernels for a device, launching block_size threads per block.
    pub fn compile(device: &Device, block_size: u32) -> GpuResult<Self> {
        if block_size == 0 {
            return Err(GpuError::Launch("block size is zero".to_string()));
        }
        Ok(Self {
            module: KernelModule::compile(device, "distance", SOURCE, &FUNCTIONS)?,
            block_size,
        })
    }

    /// Device the module is compiled for.
    pub fn device(&self) -> &Device {
        self.module.device()
    }

    /// Queue the batched cosine-similarity kernel; scores NaN when a row or the query is zero.
    pub fn cosine_batch(
        &self,
        launch: DistanceLaunch<'_>,
        query_norm_squared: f32,
        stream: &Stream,
    ) -> GpuResult<()> {
        launch.validate()?;
        self.module.launch(
            "cosine_rows",
            LaunchConfig::for_elements(launch.rows, self.block_size)?,
            stream,
            &[
                KernelArg::buffer(launch.query),
                KernelArg::buffer(launch.candidates),
                KernelArg::buffer(launch.out),
                count_arg(launch.dim)?,
                count_arg(launch.rows)?,
                KernelArg::F32(query_norm_squared),
            ],
        )
    }

    /// Queue the batched inner-product kernel.
    pub fn dot_batch(&self, launch: DistanceLaunch<'_>, stream: &Stream) -> GpuResult<()> {
        self.launch_rows("dot_rows", launch, stream)
    }

    /// Queue the batched L2 distance kernel.
    pub fn euclidean_batch(&self, launch: DistanceLaunch<'_>, stream: &Stream) -> GpuResult<()> {
        self.launch_rows("euclidean_rows", launch, stream)
    }

    /// Queue the batched squared L2 distance kernel.
    pub fn euclidean_squared_batch(
        &self,
        launch: DistanceLaunch<'_>,
        stream: &Stream,
    ) -> GpuResult<()> {
        self.launch_rows("euclidean_squared_rows", launch, stream)
    }

    /// Queue a kernel that needs nothing besides the buffers and their shape.
    fn launch_rows(
        &self,
        function: &'static str,
        launch: DistanceLaunch<'_>,
        stream: &Stream,
    ) -> GpuResult<()> {
        launch.validate()?;
        self.module.launch(
            function,
            LaunchConfig::for_elements(launch.rows, self.block_size)?,
            stream,
            &[
                KernelArg::buffer(launch.query),
                KernelArg::buffer(launch.candidates),
                KernelArg::buffer(launch.out),
                count_arg(launch.dim)?,
                count_arg(launch.rows)?,
            ],
        )
    }

    // example: 1 million scores, k = 10. first round: 123 chunks of 8192 -> 1230 winners. second
    // round: one chunk -> 10. done, and only 10 numbers have to travel back to the cpu.
    /// Select the k highest of the first rows scores, on the device; NaN scores are never picked.
    pub fn top_k(
        &self,
        scores: &DeviceBuffer<f32>,
        rows: usize,
        k: usize,
        stream: &Stream,
    ) -> GpuResult<DeviceTopK> {
        if k == 0 || k > MAX_TOP_K {
            return Err(GpuError::Launch(format!(
                "k must be between 1 and {MAX_TOP_K}, got {k}"
            )));
        }
        if rows == 0 || rows > scores.len() {
            return Err(GpuError::Launch(format!(
                "{rows} rows requested from {} scores",
                scores.len()
            )));
        }
        // a chunk always has to be bigger than k, otherwise the winners are as many as the
        // players and the loop below never ends.
        let chunk = SELECT_CHUNK.max(k * 4);
        let mut pass = self.select_pass(scores, None, rows, chunk, k, stream)?;
        while pass.scores.len() > k {
            let winners = pass.scores.len();
            pass =
                self.select_pass(&pass.scores, Some(&pass.indices), winners, chunk, k, stream)?;
        }
        Ok(pass)
    }

    /// Keep the k best of every chunk of the first count scores.
    fn select_pass(
        &self,
        scores: &DeviceBuffer<f32>,
        indices: Option<&DeviceBuffer<u32>>,
        count: usize,
        chunk: usize,
        k: usize,
        stream: &Stream,
    ) -> GpuResult<DeviceTopK> {
        let device = self.module.device();
        let chunks = count.div_ceil(chunk);
        let out = DeviceTopK {
            scores: DeviceBuffer::alloc(device, chunks * k)?,
            indices: DeviceBuffer::alloc(device, chunks * k)?,
        };
        self.module.launch(
            "select_top_k",
            LaunchConfig::for_elements(chunks, self.block_size)?,
            stream,
            &[
                KernelArg::buffer(scores),
                KernelArg::Pointer(indices.map_or(0, |buffer| buffer.handle().ptr)),
                KernelArg::U32(u32::from(indices.is_some())),
                count_arg(count)?,
                count_arg(chunk)?,
                count_arg(k)?,
                KernelArg::buffer(&out.scores),
                KernelArg::buffer(&out.indices),
            ],
        )?;
        Ok(out)
    }
}
