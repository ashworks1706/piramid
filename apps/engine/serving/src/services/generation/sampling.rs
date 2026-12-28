//! The sampling values a request may set for itself.

use piramid_core::config::SamplingConfig;

/// Sampling values a request sets. Each None leaves the default in place.
#[derive(Debug)]
pub struct Overrides {
    /// Most tokens to generate.
    pub max_new_tokens: Option<usize>,
    /// Sampling temperature.
    pub temperature: Option<f32>,
    /// Nucleus sampling probability mass.
    pub top_p: Option<f32>,
    /// Number of most likely tokens sampled from.
    pub top_k: Option<usize>,
    /// Penalty applied to tokens already generated.
    pub repetition_penalty: Option<f32>,
    /// Seed of the sampler.
    pub seed: Option<u64>,
    /// Strings that end generation.
    pub stop: Option<Vec<String>>,
}

/// Replaces each sampling value the overrides set.
pub fn apply_overrides(sampling: &mut SamplingConfig, overrides: Overrides) {
    if let Some(max_new_tokens) = overrides.max_new_tokens {
        sampling.max_new_tokens = max_new_tokens;
    }
    if let Some(temperature) = overrides.temperature {
        sampling.temperature = temperature;
    }
    if let Some(top_p) = overrides.top_p {
        sampling.top_p = Some(top_p);
    }
    if let Some(top_k) = overrides.top_k {
        sampling.top_k = Some(top_k);
    }
    if let Some(repetition_penalty) = overrides.repetition_penalty {
        sampling.repetition_penalty = repetition_penalty;
    }
    if let Some(seed) = overrides.seed {
        sampling.seed = Some(seed);
    }
    if let Some(stop) = overrides.stop {
        sampling.stop = stop;
    }
}
