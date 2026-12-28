//! The Qwen2 and Qwen3 dense decoders on candle, run one layer at a time with a page-pooled cache.

// the real model. one layer does two things:
// 1. attention -> every token looks at the tokens before it and takes what it needs
// 2. mlp -> every token thinks about it alone
// and both times the result is added to what was there before, not replaced. so a layer only has
// to say what should change.
//
// what is special here: tokens of different users go through together in one long row, and only
// inside attention they are split again. a word is not allowed to look at another users words.

use candle_core::{DType, Device, Module, Tensor};
use candle_nn::{Embedding, Linear, RmsNorm};
use piramid_core::error::InferenceError;
use piramid_hardware::gpu::Stream;

use crate::fusion::HiddenState;
use crate::inference::architecture::{
    DecoderModel, HiddenVisitor, ModelSpec, Precision, StepBatch,
};
use crate::inference::backends::candle::runtime::{dtype, runtime};
use crate::inference::backends::candle::weights::Weights;
use crate::inference::kv_cache::KvLayout;

struct Layer {
    q_proj: Linear,
    k_proj: Linear,
    v_proj: Linear,
    o_proj: Linear,
    q_norm: Option<RmsNorm>,
    k_norm: Option<RmsNorm>,
    input_norm: RmsNorm,
    post_attention_norm: RmsNorm,
    gate_proj: Linear,
    up_proj: Linear,
    down_proj: Linear,
}

/// A loaded Qwen2 or Qwen3 model and its key/value page pool.
pub struct QwenModel {
    spec: ModelSpec,
    device: Device,
    dtype: DType,
    kv_dtype: DType,
    kv_precision: Precision,
    embed: Embedding,
    layers: Vec<Layer>,
    norm: RmsNorm,
    lm_head: Linear,
    cos: Tensor,
    sin: Tensor,
    keys: Vec<Tensor>,
    values: Vec<Tensor>,
    #[cfg(feature = "gpu-cuda")]
    stream: Option<piramid_hardware::gpu::Stream>,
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

// slots 16,17,18,19 can be copied in one go. so instead of 4 copies its 1.
/// Consecutive tokens of one sequence written to consecutive cache slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteRun {
    /// First cache slot written.
    pub slot: usize,
    /// Index of the first token within the sequence.
    pub token: usize,
    /// Tokens in the run.
    pub len: usize,
}

struct SequencePass {
    offset: usize,
    len: usize,
    write_runs: Vec<WriteRun>,
    context: Tensor,
    cos: Tensor,
    sin: Tensor,
    mask: Option<Tensor>,
    logits: bool,
}

/// Hidden states and per-sequence bookkeeping for one forward step.
pub struct QwenPass {
    hidden: Tensor,
    sequences: Vec<SequencePass>,
}

impl std::fmt::Debug for QwenPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenPass")
            .field("sequences", &self.sequences.len())
            .finish_non_exhaustive()
    }
}

impl QwenModel {
    /// Build the model from checkpoint weights. Weights not used by the model are an error.
    pub fn load(
        spec: ModelSpec,
        mut weights: Weights,
        device: &Device,
        precision: Precision,
        kv_precision: Precision,
    ) -> Result<Self, InferenceError> {
        let hidden = spec.hidden_size;
        let head_dim = spec.head_dim;
        let q_width = spec.attention_heads * head_dim;
        let kv_width = spec.kv_heads * head_dim;
        let eps = spec.rms_norm_eps;

        // some checkpoints write "model." in front of every name and some dont, so look once and
        // remember.
        let root = if weights.contains("model.embed_tokens.weight") {
            "model."
        } else {
            ""
        };
        let embed_weight = weights.take(
            &format!("{root}embed_tokens.weight"),
            &[spec.vocab_size, hidden],
        )?;
        let mut layers = Vec::with_capacity(spec.layers);
        for index in 0..spec.layers {
            let prefix = format!("{root}layers.{index}");
            let mut linear = |name: &str, out: usize, inp: usize, bias: bool| {
                let weight = weights.take(&format!("{prefix}.{name}.weight"), &[out, inp])?;
                let bias = if bias {
                    Some(weights.take(&format!("{prefix}.{name}.bias"), &[out])?)
                } else {
                    None
                };
                Ok::<_, InferenceError>(Linear::new(weight, bias))
            };
            let q_proj = linear("self_attn.q_proj", q_width, hidden, spec.qkv_bias)?;
            let k_proj = linear("self_attn.k_proj", kv_width, hidden, spec.qkv_bias)?;
            let v_proj = linear("self_attn.v_proj", kv_width, hidden, spec.qkv_bias)?;
            let o_proj = linear("self_attn.o_proj", hidden, q_width, false)?;
            let gate_proj = linear("mlp.gate_proj", spec.intermediate_size, hidden, false)?;
            let up_proj = linear("mlp.up_proj", spec.intermediate_size, hidden, false)?;
            let down_proj = linear("mlp.down_proj", hidden, spec.intermediate_size, false)?;
            let mut norm = |name: &str, size: usize| {
                Ok::<_, InferenceError>(RmsNorm::new(
                    weights.take(&format!("{prefix}.{name}.weight"), &[size])?,
                    eps,
                ))
            };
            let (q_norm, k_norm) = if spec.qk_norm {
                (
                    Some(norm("self_attn.q_norm", head_dim)?),
                    Some(norm("self_attn.k_norm", head_dim)?),
                )
            } else {
                (None, None)
            };
            layers.push(Layer {
                q_proj,
                k_proj,
                v_proj,
                o_proj,
                q_norm,
                k_norm,
                input_norm: norm("input_layernorm", hidden)?,
                post_attention_norm: norm("post_attention_layernorm", hidden)?,
                gate_proj,
                up_proj,
                down_proj,
            });
        }
        let norm = RmsNorm::new(weights.take(&format!("{root}norm.weight"), &[hidden])?, eps);
        // tied = the same table is used twice: at the start number -> meaning, at the end meaning
        // -> number. saves a lot, because this table is one of the biggest.
        let lm_head = if spec.tie_word_embeddings && !weights.contains("lm_head.weight") {
            Linear::new(embed_weight.clone(), None)
        } else {
            Linear::new(
                weights.take("lm_head.weight", &[spec.vocab_size, hidden])?,
                None,
            )
        };
        // something left over? then this model has a part we dont know about, and the output
        // would be a bit wrong without any error. better stop.
        let unused = weights.remaining();
        if !unused.is_empty() {
            return Err(InferenceError::Load(format!(
                "checkpoint holds tensors the model does not use: {}",
                unused.join(", ")
            )));
        }

        let model_dtype = dtype(precision);
        let (cos, sin) = rotary_tables(&spec, model_dtype, device)?;
        #[cfg(feature = "gpu-cuda")]
        let stream = match device.location() {
            candle_core::DeviceLocation::Cuda { gpu_id } => {
                let gpu = piramid_hardware::gpu::Device::open(gpu_id)
                    .map_err(|error| InferenceError::Unavailable(error.to_string()))?;
                Some(piramid_hardware::gpu::Stream::per_thread(&gpu))
            }
            _ => None,
        };
        Ok(Self {
            embed: Embedding::new(embed_weight, hidden),
            spec,
            device: device.clone(),
            dtype: model_dtype,
            kv_dtype: dtype(kv_precision),
            kv_precision,
            layers,
            norm,
            lm_head,
            cos,
            sin,
            keys: Vec::new(),
            values: Vec::new(),
            #[cfg(feature = "gpu-cuda")]
            stream,
        })
    }

    // q = what am i looking for? k = what do i have? v = what do i give you if we match?
    //
    // steps:
    // 1. make q, k, v from every token
    // 2. turn q and k by their position (rope), so the model knows who comes before whom
    // 3. write the new k and v in the cache
    // 4. read all k and v of this sequence, old and new
    // 5. q * k = how well do we match -> softmax -> mix the v with it
    fn attention(
        &self,
        layer: usize,
        normed: &Tensor,
        pass: &QwenPass,
    ) -> candle_core::Result<Tensor> {
        let weights = &self.layers[layer];
        let (key_store, value_store) = (&self.keys[layer], &self.values[layer]);
        let spec = &self.spec;
        let head_dim = spec.head_dim;
        // how many query heads share one key/value head. 14 / 2 = 7.
        let groups = spec.attention_heads / spec.kv_heads;
        let q_all = weights.q_proj.forward(normed)?;
        let k_all = weights.k_proj.forward(normed)?;
        let v_all = weights.v_proj.forward(normed)?;
        // without this the scores get bigger the wider the head is, and then softmax gives 100%
        // to one token and nothing to the rest.
        let scale = 1.0 / (head_dim as f64).sqrt();

        let mut outputs = Vec::with_capacity(pass.sequences.len());
        for sequence in &pass.sequences {
            let len = sequence.len;
            let tokens_first = |tensor: &Tensor, heads: usize| {
                tensor
                    .narrow(1, sequence.offset, len)?
                    .reshape((1, len, heads, head_dim))
            };
            let mut q = tokens_first(&q_all, spec.attention_heads)?
                .transpose(1, 2)?
                .contiguous()?;
            let mut k = tokens_first(&k_all, spec.kv_heads)?;
            if let (Some(q_norm), Some(k_norm)) = (&weights.q_norm, &weights.k_norm) {
                // only qwen3 has this. it brings q and k to a normal size first, so the scores
                // cant explode.
                q = q_norm.forward(&q)?;
                k = k_norm.forward(&k)?;
            }
            // before the cache, so the position is already inside the saved keys and we never
            // have to do it again for old tokens.
            let q = candle_nn::rotary_emb::rope(&q, &sequence.cos, &sequence.sin)?;
            let k = candle_nn::rotary_emb::rope_thd(&k, &sequence.cos, &sequence.sin)?;

            let k_rows = k.squeeze(0)?.to_dtype(self.kv_dtype)?;
            let v_rows = tokens_first(&v_all, spec.kv_heads)?
                .squeeze(0)?
                .to_dtype(self.kv_dtype)?
                .contiguous()?;
            // write first and read after. so a new token finds itself in the cache too, like any
            // other.
            for run in &sequence.write_runs {
                key_store.slice_set(&k_rows.narrow(0, run.token, run.len)?, 0, run.slot)?;
                value_store.slice_set(&v_rows.narrow(0, run.token, run.len)?, 0, run.slot)?;
            }

            let gather = |store: &Tensor| -> candle_core::Result<Tensor> {
                let rows = store
                    // the pages are all over the place, like 3, 8, 1. this picks them in the
                    // right order.
                    .index_select(&sequence.context, 0)?
                    .to_dtype(self.dtype)?;
                let context = rows.dim(0)?;
                let heads = rows.transpose(0, 1)?.unsqueeze(0)?;
                if groups == 1 {
                    heads.contiguous()
                } else {
                    heads
                        .unsqueeze(2)?
                        // 2 kv heads have to look like 14, so everyone is repeated 7 times.
                        .expand((1, spec.kv_heads, groups, context, head_dim))?
                        .reshape((1, spec.attention_heads, context, head_dim))
                }
            };
            let k_context = gather(key_store)?;
            let v_context = gather(value_store)?;

            let mut scores = (q.matmul(&k_context.t()?)? * scale)?;
            if let Some(mask) = &sequence.mask {
                scores = scores.broadcast_add(mask)?;
            }
            let probabilities = candle_nn::ops::softmax_last_dim(&scores)?;
            let mixed = probabilities.matmul(&v_context)?;
            outputs.push(mixed.transpose(1, 2)?.reshape((
                1,
                len,
                spec.attention_heads * head_dim,
            ))?);
        }
        let joined = Tensor::cat(&outputs, 1)?;
        weights.o_proj.forward(&joined)
    }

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
        let slice = cuda.as_cuda_slice::<f32>().map_err(runtime)?;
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
            .map_err(runtime)
    }

    fn prepare(&self, batch: &StepBatch) -> Result<QwenPass, InferenceError> {
        if self.keys.is_empty() {
            return Err(InferenceError::Runtime(
                "cache storage is not allocated".to_string(),
            ));
        }
        let slots = self.keys[0].dim(0).map_err(runtime)?;
        let mut tokens = Vec::with_capacity(batch.tokens());
        let mut sequences = Vec::with_capacity(batch.sequences.len());
        for step in &batch.sequences {
            let len = step.tokens.len();
            if len == 0 {
                return Err(InferenceError::Runtime(
                    "a step sequence has no tokens".to_string(),
                ));
            }
            if step.write_slots.len() != len || step.context_slots.len() != step.start + len {
                return Err(InferenceError::Runtime(format!(
                    "a step sequence of {len} tokens at {} has {} write slots and {} context slots",
                    step.start,
                    step.write_slots.len(),
                    step.context_slots.len()
                )));
            }
            if step.start + len > self.spec.max_position_embeddings {
                return Err(InferenceError::InvalidRequest(format!(
                    "position {} exceeds the model limit of {}",
                    step.start + len,
                    self.spec.max_position_embeddings
                )));
            }
            if let Some(&slot) = step
                .context_slots
                .iter()
                .chain(&step.write_slots)
                .find(|&&slot| slot as usize >= slots)
            {
                return Err(InferenceError::Runtime(format!(
                    "slot {slot} is outside the {slots} slot cache"
                )));
            }
            let offset = tokens.len();
            tokens.extend_from_slice(&step.tokens);
            let context =
                Tensor::from_slice(&step.context_slots, step.context_slots.len(), &self.device)
                    .map_err(runtime)?;
            let cos = self.cos.narrow(0, step.start, len).map_err(runtime)?;
            let sin = self.sin.narrow(0, step.start, len).map_err(runtime)?;
            // one token alone has nobody after it, so there is nothing to hide.
            let mask = if len > 1 {
                Some(causal_mask(len, step.start, self.dtype, &self.device).map_err(runtime)?)
            } else {
                None
            };
            sequences.push(SequencePass {
                offset,
                len,
                write_runs: runs(&step.write_slots),
                context,
                cos,
                sin,
                mask,
                logits: step.logits,
            });
        }
        let ids = Tensor::from_slice(&tokens, (1, tokens.len()), &self.device).map_err(runtime)?;
        let hidden = self.embed.forward(&ids).map_err(runtime)?;
        Ok(QwenPass { hidden, sequences })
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
            keys.push(Tensor::zeros(shape, self.kv_dtype, &self.device).map_err(runtime)?);
            values.push(Tensor::zeros(shape, self.kv_dtype, &self.device).map_err(runtime)?);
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
        self.run_layer(pass, layer).map_err(runtime)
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
        let hidden_size = self.spec.hidden_size;
        // the model works in fp16 but the vector search in f32, so change it for the hook and
        // change it back after.
        let rows = pass
            .hidden
            .narrow(1, offset, len)
            .and_then(|rows| rows.to_dtype(DType::F32))
            .and_then(|rows| rows.contiguous())
            .map_err(runtime)?;
        let replacement = match self.device_rows(&rows, visit)? {
            Some(()) => rows.to_dtype(self.dtype).map_err(runtime)?,
            None => {
                let mut host = rows
                    .flatten_all()
                    .and_then(|rows| rows.to_vec1::<f32>())
                    .map_err(runtime)?;
                visit(HiddenState::Host(&mut host), None)?;
                Tensor::from_vec(host, (1, len, hidden_size), &self.device)
                    .and_then(|rows| rows.to_dtype(self.dtype))
                    .map_err(runtime)?
            }
        };
        let total = pass.hidden.dim(1).map_err(runtime)?;
        // only one sequence in here? then just swap it. otherwise cut the long row, put the new
        // part in, and glue it together again.
        if offset == 0 && len == total {
            pass.hidden = replacement;
            return Ok(());
        }
        let before = pass.hidden.narrow(1, 0, offset).map_err(runtime)?;
        let after = pass
            .hidden
            .narrow(1, offset + len, total - offset - len)
            .map_err(runtime)?;
        pass.hidden = Tensor::cat(&[&before, &replacement, &after], 1).map_err(runtime)?;
        Ok(())
    }

    fn finish(&mut self, pass: QwenPass) -> Result<Vec<Vec<f32>>, InferenceError> {
        let Some(normed) = self.last_token_states(&pass)? else {
            return Ok(Vec::new());
        };
        self.lm_head
            .forward(&normed)
            .and_then(|logits| logits.to_dtype(DType::F32))
            .and_then(|logits| logits.to_vec2::<f32>())
            .map_err(runtime)
    }

    fn pool(&mut self, pass: QwenPass) -> Result<Vec<Vec<f32>>, InferenceError> {
        let Some(normed) = self.last_token_states(&pass)? else {
            return Ok(Vec::new());
        };
        normed
            .to_dtype(DType::F32)
            .and_then(|states| states.to_vec2::<f32>())
            .map_err(runtime)
    }
}

// rope: turn the vector a bit for every position, like the hands of a clock. some hands are fast,
// some are slow, and together they tell you the position. cos and sin never change, so calculate
// them once for all positions.
fn rotary_tables(
    spec: &ModelSpec,
    dtype: DType,
    device: &Device,
) -> Result<(Tensor, Tensor), InferenceError> {
    let half = spec.head_dim / 2;
    let positions = spec.max_position_embeddings;
    let inverse: Vec<f32> = (0..half)
        .map(|i| 1.0 / spec.rope_theta.powf((2 * i) as f64 / spec.head_dim as f64) as f32)
        .collect();
    let end = u32::try_from(positions).map_err(|_| {
        InferenceError::Load(format!(
            "max_position_embeddings {positions} does not fit a u32 position"
        ))
    })?;
    let build = || -> candle_core::Result<(Tensor, Tensor)> {
        let inverse = Tensor::from_vec(inverse, (1, half), device)?;
        let steps = Tensor::arange(0u32, end, device)?
            .to_dtype(DType::F32)?
            .reshape((positions, 1))?;
        let angles = steps.matmul(&inverse)?;
        Ok((
            angles.cos()?.to_dtype(dtype)?,
            angles.sin()?.to_dtype(dtype)?,
        ))
    };
    build().map_err(runtime)
}

// 0 = you can look, -infinity = you cant. why infinity? it gets added to the score, and softmax
// makes exactly 0% out of it. with 3 tokens:
// [0, -inf, -inf]
// [0,   0,  -inf]
// [0,   0,    0 ]
fn causal_mask(
    len: usize,
    start: usize,
    dtype: DType,
    device: &Device,
) -> candle_core::Result<Tensor> {
    let context = start + len;
    let values: Vec<f32> = (0..len)
        .flat_map(|row| {
            (0..context).map(move |column| {
                if column <= start + row {
                    0.0
                } else {
                    f32::NEG_INFINITY
                }
            })
        })
        .collect();
    Tensor::from_vec(values, (len, context), device)?.to_dtype(dtype)
}

// example: slots [4, 5, 6, 20, 21] -> (slot 4, 3 long), (slot 20, 2 long).
/// Contiguous runs of slots, each starting at a slot and a token index.
pub fn runs(slots: &[u32]) -> Vec<WriteRun> {
    let mut runs: Vec<WriteRun> = Vec::new();
    for (token, &slot) in slots.iter().enumerate() {
        let slot = slot as usize;
        match runs.last_mut() {
            Some(run) if run.slot + run.len == slot && run.token + run.len == token => {
                run.len += 1;
            }
            _ => runs.push(WriteRun {
                slot,
                token,
                len: 1,
            }),
        }
    }
    runs
}

/// Tiny randomly initialised models for driver and scheduler tests.
#[cfg(feature = "test-support")]
pub mod testing {
    #![allow(clippy::unwrap_used, reason = "test fixtures")]

    use std::collections::HashMap;

    use candle_core::{DType, Device, Tensor};

    use super::QwenModel;
    use crate::inference::architecture::{Architecture, ModelSpec, Precision};
    use crate::inference::backends::candle::weights::Weights;

    /// The spec of a two layer model with a 64 wide residual stream.
    fn tiny_spec(architecture: Architecture) -> ModelSpec {
        ModelSpec {
            architecture,
            vocab_size: 97,
            hidden_size: 64,
            intermediate_size: 128,
            layers: 2,
            attention_heads: 4,
            kv_heads: 2,
            head_dim: 16,
            qkv_bias: architecture == Architecture::Qwen2,
            qk_norm: architecture == Architecture::Qwen3,
            rope_theta: 10_000.0,
            rms_norm_eps: 1e-6,
            max_position_embeddings: 256,
            tie_word_embeddings: true,
            stored_precision: Precision::F32,
            eos_token_ids: vec![96],
        }
    }

    /// Deterministic weights for a spec.
    fn tiny_weights(spec: &ModelSpec, seed: u64) -> HashMap<String, Tensor> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut tensor = |shape: &[usize], scale: f32| {
            let count: usize = shape.iter().product();
            let values: Vec<f32> = (0..count)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    ((state >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * scale
                })
                .collect();
            Tensor::from_vec(values, shape, &Device::Cpu).unwrap()
        };
        let mut map = HashMap::new();
        let h = spec.hidden_size;
        let q = spec.attention_heads * spec.head_dim;
        let kv = spec.kv_heads * spec.head_dim;
        map.insert(
            "model.embed_tokens.weight".to_string(),
            tensor(&[spec.vocab_size, h], 1.0),
        );
        for layer in 0..spec.layers {
            let p = format!("model.layers.{layer}");
            for (name, shape) in [
                ("self_attn.q_proj.weight", vec![q, h]),
                ("self_attn.k_proj.weight", vec![kv, h]),
                ("self_attn.v_proj.weight", vec![kv, h]),
                ("self_attn.o_proj.weight", vec![h, q]),
                ("mlp.gate_proj.weight", vec![spec.intermediate_size, h]),
                ("mlp.up_proj.weight", vec![spec.intermediate_size, h]),
                ("mlp.down_proj.weight", vec![h, spec.intermediate_size]),
            ] {
                map.insert(format!("{p}.{name}"), tensor(&shape, 0.4));
            }
            for (name, size) in [
                ("input_layernorm.weight", h),
                ("post_attention_layernorm.weight", h),
            ] {
                map.insert(format!("{p}.{name}"), (tensor(&[size], 0.2) + 1.0).unwrap());
            }
            if spec.qkv_bias {
                for (name, size) in [("q_proj", q), ("k_proj", kv), ("v_proj", kv)] {
                    map.insert(format!("{p}.self_attn.{name}.bias"), tensor(&[size], 0.1));
                }
            }
            if spec.qk_norm {
                for name in ["q_norm", "k_norm"] {
                    map.insert(
                        format!("{p}.self_attn.{name}.weight"),
                        (tensor(&[spec.head_dim], 0.2) + 1.0).unwrap(),
                    );
                }
            }
        }
        map.insert(
            "model.norm.weight".to_string(),
            (tensor(&[h], 0.2) + 1.0).unwrap(),
        );
        map
    }

    /// A loaded tiny model on the CPU with a cache of slots tokens.
    pub fn tiny_model(architecture: Architecture, seed: u64, slots: usize) -> QwenModel {
        tiny_model_on(architecture, seed, slots, &Device::Cpu)
    }

    /// A loaded tiny model on a device with a cache of slots tokens.
    pub fn tiny_model_on(
        architecture: Architecture,
        seed: u64,
        slots: usize,
        device: &Device,
    ) -> QwenModel {
        use crate::inference::architecture::DecoderModel;
        let spec = tiny_spec(architecture);
        let tensors = tiny_weights(&spec, seed)
            .into_iter()
            .map(|(name, tensor)| (name, tensor.to_device(device).unwrap()))
            .collect();
        let weights = Weights::from_tensors(tensors, DType::F32);
        let mut model =
            QwenModel::load(spec, weights, device, Precision::F32, Precision::F32).unwrap();
        model.allocate_cache(slots).unwrap();
        model
    }

    /// Remove the key and value cache storage of every layer.
    pub fn drop_cache_storage(model: &mut QwenModel) {
        model.keys.clear();
        model.values.clear();
    }
}
