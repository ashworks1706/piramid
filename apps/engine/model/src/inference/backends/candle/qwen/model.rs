//! The model itself: its weights, its cache, and the layer that runs over both.

use candle_core::{DType, Device, Module, Tensor};
use candle_nn::{Embedding, Linear, RmsNorm};
use piramid_core::error::InferenceError;
use piramid_hardware::gpu::Stream;

use super::QwenPass;
use crate::fusion::HiddenState;
use crate::inference::architecture::{
    DecoderModel, HiddenVisitor, ModelSpec, Precision, StepBatch,
};
use crate::inference::backends::candle::runtime::candle_error;
use crate::inference::kv_cache::KvLayout;

/// The weights of one decoder layer.
pub(super) struct Layer {
    pub(super) q_proj: Linear,
    pub(super) k_proj: Linear,
    pub(super) v_proj: Linear,
    pub(super) o_proj: Linear,
    pub(super) q_norm: Option<RmsNorm>,
    pub(super) k_norm: Option<RmsNorm>,
    pub(super) input_norm: RmsNorm,
    pub(super) post_attention_norm: RmsNorm,
    pub(super) gate_proj: Linear,
    pub(super) up_proj: Linear,
    pub(super) down_proj: Linear,
}

/// A loaded Qwen2 or Qwen3 model and its key/value page pool.
pub struct QwenModel {
    pub(super) spec: ModelSpec,
    pub(super) device: Device,
    pub(super) dtype: DType,
    pub(super) kv_dtype: DType,
    pub(super) kv_precision: Precision,
    pub(super) embed: Embedding,
    pub(super) layers: Vec<Layer>,
    pub(super) norm: RmsNorm,
    pub(super) lm_head: Linear,
    pub(super) cos: Tensor,
    pub(super) sin: Tensor,
    pub(super) keys: Vec<Tensor>,
    pub(super) values: Vec<Tensor>,
    #[cfg(feature = "gpu-cuda")]
    pub(super) stream: Option<Stream>,
}

impl std::fmt::Debug for QwenModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenModel")
            .field("architecture", &self.spec.architecture)
            .field("layers", &self.spec.layers)
            .field("dtype", &self.dtype)
            .field("kv_dtype", &self.kv_dtype)
            .finish_non_exhaustive()
    }
}

impl DecoderModel for QwenModel {
    type Pass = QwenPass;

    fn spec(&self) -> &ModelSpec {
        &self.spec
    }

    fn kv_layout(&self) -> KvLayout {
        self.spec.kv_layout(self.kv_precision)
    }

    #[cfg(feature = "gpu-cuda")]
    fn stream(&self) -> Option<&Stream> {
        self.stream.as_ref()
    }

    #[cfg(not(feature = "gpu-cuda"))]
    fn stream(&self) -> Option<&Stream> {
        None
    }

    // everything at once at the start. then it cant happen that the memory is gone in the middle
    // of somebodys answer.
    fn allocate_cache(&mut self, slots: usize) -> Result<(), InferenceError> {
        self.keys.clear();
        self.values.clear();
        let shape = (slots, self.spec.kv_heads, self.spec.head_dim);
        let mut keys = Vec::with_capacity(self.spec.layers);
        let mut values = Vec::with_capacity(self.spec.layers);
        for _ in 0..self.spec.layers {
            keys.push(Tensor::zeros(shape, self.kv_dtype, &self.device).map_err(candle_error)?);
            values.push(Tensor::zeros(shape, self.kv_dtype, &self.device).map_err(candle_error)?);
        }
        self.keys = keys;
        self.values = values;
        Ok(())
    }

    fn begin(&mut self, batch: &StepBatch) -> Result<QwenPass, InferenceError> {
        self.prepare(batch)
    }

    fn layer(&mut self, pass: &mut QwenPass, layer: usize) -> Result<(), InferenceError> {
        if layer >= self.layers.len() {
            return Err(InferenceError::Runtime(format!(
                "layer {layer} of a {} layer model",
                self.layers.len()
            )));
        }
        if layer >= self.keys.len() || layer >= self.values.len() {
            return Err(InferenceError::Runtime(
                "cache storage is not allocated".to_string(),
            ));
        }
        self.run_layer(pass, layer).map_err(candle_error)
    }

    fn with_hidden(
        &mut self,
        pass: &mut QwenPass,
        sequence: usize,
        visit: &mut HiddenVisitor<'_>,
    ) -> Result<(), InferenceError> {
        let step = pass.sequences.get(sequence).ok_or_else(|| {
            InferenceError::Runtime(format!("the pass has no sequence {sequence}"))
        })?;
        let (offset, len) = (step.offset, step.len);
        // the model works in fp16 but the vector search in f32, so change it for the hook and
        // change it back after.
        let rows = pass
            .hidden
            .narrow(1, offset, len)
            .and_then(|rows| rows.to_dtype(DType::F32))
            .and_then(|rows| rows.contiguous())
            .map_err(candle_error)?;
        let visited = match self.device_rows(&rows, visit)? {
            Some(()) => rows,
            None => visit_host_rows(&rows, visit)?,
        };
        visited
            .to_dtype(self.dtype)
            .and_then(|rows| replace_rows(&pass.hidden, offset, rows))
            .map(|hidden| pass.hidden = hidden)
            .map_err(candle_error)
    }

    fn finish(&mut self, pass: QwenPass) -> Result<Vec<Vec<f32>>, InferenceError> {
        let Some(normed) = self.last_token_states(&pass)? else {
            return Ok(Vec::new());
        };
        self.lm_head
            .forward(&normed)
            .and_then(|logits| logits.to_dtype(DType::F32))
            .and_then(|logits| logits.to_vec2::<f32>())
            .map_err(candle_error)
    }

    fn pool(&mut self, pass: QwenPass) -> Result<Vec<Vec<f32>>, InferenceError> {
        let Some(normed) = self.last_token_states(&pass)? else {
            return Ok(Vec::new());
        };
        normed
            .to_dtype(DType::F32)
            .and_then(|states| states.to_vec2::<f32>())
            .map_err(candle_error)
    }
}

impl QwenModel {
    /// Run one decoder layer: attention, then the feed-forward part.
    fn run_layer(&self, pass: &mut QwenPass, layer: usize) -> candle_core::Result<()> {
        let weights = &self.layers[layer];
        let residual = &pass.hidden;
        let normed = weights.input_norm.forward(residual)?;
        let attended = self.attention(layer, &normed, pass)?;
        let hidden = (residual + attended)?;
        let normed = weights.post_attention_norm.forward(&hidden)?;
        // the gate says for every number how much of it goes through. so its not just "calculate
        // something" but also "is that even important right now?"
        let gate = weights.gate_proj.forward(&normed)?.silu()?;
        let up = weights.up_proj.forward(&normed)?;
        let mlp = weights.down_proj.forward(&(gate * up)?)?;
        pass.hidden = (hidden + mlp)?;
        Ok(())
    }

    // for 500 prompt tokens we only need the scores after the last one. the other 499 would be
    // 499 * 150000 numbers for nothing.
    /// The normalised last-token hidden state of every sequence that asked for logits.
    fn last_token_states(&self, pass: &QwenPass) -> Result<Option<Tensor>, InferenceError> {
        let last = pass
            .sequences
            .iter()
            .filter(|sequence| sequence.logits)
            .map(|sequence| {
                u32::try_from(sequence.offset + sequence.len - 1).map_err(|_| {
                    InferenceError::Runtime("a step holds more than u32::MAX tokens".to_string())
                })
            })
            .collect::<Result<Vec<u32>, _>>()?;
        if last.is_empty() {
            return Ok(None);
        }
        Tensor::from_slice(&last, last.len(), &self.device)
            .and_then(|index| pass.hidden.squeeze(0)?.index_select(&index, 0))
            .and_then(|rows| self.norm.forward(&rows))
            .map(Some)
            .map_err(candle_error)
    }

    // gives a hook the real address on the gpu, no copy. thats also why there are so many checks
    // here: with a wrong address nobody stops you.
    /// Visit contiguous f32 rows in place on the device buffer backing them; None means CPU rows.
    #[cfg(feature = "gpu-cuda")]
    fn device_rows(
        &self,
        rows: &Tensor,
        visit: &mut HiddenVisitor<'_>,
    ) -> Result<Option<()>, InferenceError> {
        use candle_core::cuda_backend::cudarc::driver::DevicePtr;

        let Some(stream) = &self.stream else {
            return Ok(None);
        };
        let gpu = stream.device();
        if !rows.is_contiguous() {
            return Err(InferenceError::Runtime(
                "hidden rows handed to a device visitor are not contiguous".to_string(),
            ));
        }
        let (storage, layout) = rows.storage_and_layout();
        let candle_core::Storage::Cuda(cuda) = &*storage else {
            return Err(InferenceError::Runtime(
                "a CUDA model holds hidden states off the device".to_string(),
            ));
        };
        let slice = cuda.as_cuda_slice::<f32>().map_err(candle_error)?;
        // The storage guard and the stream record are held until visit returns.
        let (base, _record) = slice.device_ptr(slice.stream());
        let offset = layout
            .start_offset()
            .checked_mul(std::mem::size_of::<f32>())
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or_else(|| {
                InferenceError::Runtime("hidden row offset overflows a device address".to_string())
            })?;
        let mut buffer = piramid_hardware::gpu::DeviceBuffer::<f32>::borrowed(
            gpu,
            base + offset,
            layout.shape().elem_count(),
        )
        .map_err(|error| InferenceError::Runtime(error.to_string()))?;
        visit(HiddenState::Device(&mut buffer), Some(stream))?;
        Ok(Some(()))
    }

    #[cfg(not(feature = "gpu-cuda"))]
    fn device_rows(
        &self,
        _rows: &Tensor,
        _visit: &mut HiddenVisitor<'_>,
    ) -> Result<Option<()>, InferenceError> {
        Ok(None)
    }
}

/// Copy rows to host memory, let the visitor change them, and return them on their device.
fn visit_host_rows(rows: &Tensor, visit: &mut HiddenVisitor<'_>) -> Result<Tensor, InferenceError> {
    let mut host = rows
        .flatten_all()
        .and_then(|rows| rows.to_vec1::<f32>())
        .map_err(candle_error)?;
    visit(HiddenState::Host(&mut host), None)?;
    Tensor::from_vec(host, rows.shape(), rows.device()).map_err(candle_error)
}

/// The hidden states with the tokens from offset on replaced by rows.
fn replace_rows(hidden: &Tensor, offset: usize, rows: Tensor) -> candle_core::Result<Tensor> {
    let len = rows.dim(1)?;
    let total = hidden.dim(1)?;
    // only one sequence in here? then just swap it. otherwise cut the long row, put the new part
    // in, and glue it together again.
    if offset == 0 && len == total {
        return Ok(rows);
    }
    let before = hidden.narrow(1, 0, offset)?;
    let after = hidden.narrow(1, offset + len, total - offset - len)?;
    Tensor::cat(&[&before, &rows, &after], 1)
}
