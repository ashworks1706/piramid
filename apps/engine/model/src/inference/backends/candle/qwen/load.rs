//! Building a [QwenModel] from the named tensors of a checkpoint.

use candle_core::Device;
use candle_nn::{Embedding, Linear, RmsNorm};
use piramid_core::error::InferenceError;

use super::model::Layer;
use super::rotary::rotary_tables;
use super::QwenModel;
use crate::inference::architecture::{ModelSpec, Precision};
use crate::inference::backends::candle::runtime::dtype;
use crate::inference::backends::candle::weights::Weights;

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
        // some checkpoints write "model." in front of every name and some dont, so look once and
        // remember.
        let root = if weights.contains("model.embed_tokens.weight") {
            "model."
        } else {
            ""
        };
        let embed_name = format!("{root}embed_tokens.weight");
        let embed_weight = weights.take(&embed_name, &[spec.vocab_size, hidden])?;
        let layers = (0..spec.layers)
            .map(|index| load_layer(&spec, &mut weights, &format!("{root}layers.{index}")))
            .collect::<Result<Vec<Layer>, _>>()?;
        let norm = take_norm(
            &mut weights,
            &format!("{root}norm"),
            hidden,
            spec.rms_norm_eps,
        )?;
        // tied = the same table is used twice: at the start number -> meaning, at the end meaning
        // -> number. saves a lot, because this table is one of the biggest.
        let lm_head = if spec.tie_word_embeddings && !weights.contains("lm_head.weight") {
            Linear::new(embed_weight.clone(), None)
        } else {
            take_linear(&mut weights, "lm_head", spec.vocab_size, hidden, false)?
        };
        // something left over? then this model has a part we dont know about, and the output would
        // be a bit wrong without any error. better stop.
        let unused = weights.remaining();
        if !unused.is_empty() {
            return Err(InferenceError::Load(format!(
                "checkpoint holds tensors the model does not use: {}",
                unused.join(", ")
            )));
        }

        let dtype_of_weights = dtype(precision);
        let (cos, sin) = rotary_tables(&spec, dtype_of_weights, device)?;
        Ok(Self {
            embed: Embedding::new(embed_weight, hidden),
            spec,
            device: device.clone(),
            dtype: dtype_of_weights,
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
            stream: open_stream(device)?,
        })
    }
}

/// The weights of one decoder layer, named under prefix.
fn load_layer(
    spec: &ModelSpec,
    weights: &mut Weights,
    prefix: &str,
) -> Result<Layer, InferenceError> {
    let hidden = spec.hidden_size;
    let inner = spec.intermediate_size;
    let q_width = spec.attention_heads * spec.head_dim;
    let kv_width = spec.kv_heads * spec.head_dim;

    let mut linear = |name: &str, output: usize, input: usize, has_bias: bool| {
        take_linear(
            weights,
            &format!("{prefix}.{name}"),
            output,
            input,
            has_bias,
        )
    };
    let q_proj = linear("self_attn.q_proj", q_width, hidden, spec.qkv_bias)?;
    let k_proj = linear("self_attn.k_proj", kv_width, hidden, spec.qkv_bias)?;
    let v_proj = linear("self_attn.v_proj", kv_width, hidden, spec.qkv_bias)?;
    let o_proj = linear("self_attn.o_proj", hidden, q_width, false)?;
    let gate_proj = linear("mlp.gate_proj", inner, hidden, false)?;
    let up_proj = linear("mlp.up_proj", inner, hidden, false)?;
    let down_proj = linear("mlp.down_proj", hidden, inner, false)?;

    let mut norm = |name: &str, size: usize| {
        take_norm(
            weights,
            &format!("{prefix}.{name}"),
            size,
            spec.rms_norm_eps,
        )
    };
    let (q_norm, k_norm) = if spec.qk_norm {
        (
            Some(norm("self_attn.q_norm", spec.head_dim)?),
            Some(norm("self_attn.k_norm", spec.head_dim)?),
        )
    } else {
        (None, None)
    };
    Ok(Layer {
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
    })
}

/// The projection called name, from input numbers to output numbers.
fn take_linear(
    weights: &mut Weights,
    name: &str,
    output: usize,
    input: usize,
    has_bias: bool,
) -> Result<Linear, InferenceError> {
    let weight = weights.take(&format!("{name}.weight"), &[output, input])?;
    let bias = if has_bias {
        Some(weights.take(&format!("{name}.bias"), &[output])?)
    } else {
        None
    };
    Ok(Linear::new(weight, bias))
}

/// The normalisation called name, over size numbers.
fn take_norm(
    weights: &mut Weights,
    name: &str,
    size: usize,
    epsilon: f64,
) -> Result<RmsNorm, InferenceError> {
    let weight = weights.take(&format!("{name}.weight"), &[size])?;
    Ok(RmsNorm::new(weight, epsilon))
}

/// The stream candle queues its work on, for hooks that work on the same device. None on the cpu.
#[cfg(feature = "gpu-cuda")]
fn open_stream(device: &Device) -> Result<Option<piramid_hardware::gpu::Stream>, InferenceError> {
    let candle_core::DeviceLocation::Cuda { gpu_id } = device.location() else {
        return Ok(None);
    };
    let gpu = piramid_hardware::gpu::Device::open(gpu_id)
        .map_err(|error| InferenceError::Unavailable(error.to_string()))?;
    Ok(Some(piramid_hardware::gpu::Stream::per_thread(&gpu)))
}
