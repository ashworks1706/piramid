//! Tiny randomly initialised models for driver and scheduler tests.

#![allow(clippy::unwrap_used, reason = "test fixtures")]

use std::collections::HashMap;

use candle_core::{DType, Device, Tensor};

use super::QwenModel;
use crate::inference::architecture::{Architecture, DecoderModel, ModelSpec, Precision};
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
    let hidden = spec.hidden_size;
    let inner = spec.intermediate_size;
    let q_width = spec.attention_heads * spec.head_dim;
    let kv_width = spec.kv_heads * spec.head_dim;

    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut random = |shape: &[usize], scale: f32| {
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
    let mut weights = HashMap::new();
    weights.insert(
        "model.embed_tokens.weight".to_string(),
        random(&[spec.vocab_size, hidden], 1.0),
    );
    for layer in 0..spec.layers {
        let prefix = format!("model.layers.{layer}");
        for (name, shape) in [
            ("self_attn.q_proj", [q_width, hidden]),
            ("self_attn.k_proj", [kv_width, hidden]),
            ("self_attn.v_proj", [kv_width, hidden]),
            ("self_attn.o_proj", [hidden, q_width]),
            ("mlp.gate_proj", [inner, hidden]),
            ("mlp.up_proj", [inner, hidden]),
            ("mlp.down_proj", [hidden, inner]),
        ] {
            weights.insert(format!("{prefix}.{name}.weight"), random(&shape, 0.4));
        }
        for name in ["input_layernorm", "post_attention_layernorm"] {
            let norm = (random(&[hidden], 0.2) + 1.0).unwrap();
            weights.insert(format!("{prefix}.{name}.weight"), norm);
        }
        if spec.qkv_bias {
            for (name, size) in [
                ("q_proj", q_width),
                ("k_proj", kv_width),
                ("v_proj", kv_width),
            ] {
                let bias = random(&[size], 0.1);
                weights.insert(format!("{prefix}.self_attn.{name}.bias"), bias);
            }
        }
        if spec.qk_norm {
            for name in ["q_norm", "k_norm"] {
                let norm = (random(&[spec.head_dim], 0.2) + 1.0).unwrap();
                weights.insert(format!("{prefix}.self_attn.{name}.weight"), norm);
            }
        }
    }
    let norm = (random(&[hidden], 0.2) + 1.0).unwrap();
    weights.insert("model.norm.weight".to_string(), norm);
    weights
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
    let spec = tiny_spec(architecture);
    let tensors = tiny_weights(&spec, seed)
        .into_iter()
        .map(|(name, tensor)| (name, tensor.to_device(device).unwrap()))
        .collect();
    let weights = Weights::from_tensors(tensors, DType::F32);
    let mut model = QwenModel::load(spec, weights, device, Precision::F32, Precision::F32).unwrap();
    model.allocate_cache(slots).unwrap();
    model
}

/// Remove the key and value cache storage of every layer.
pub fn drop_cache_storage(model: &mut QwenModel) {
    model.keys.clear();
    model.values.clear();
}
