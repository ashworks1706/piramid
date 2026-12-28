//! Turns logits into tokens: repetition penalty, then greedy or temperature/top-k/top-p sampling.

// logits = one score per word in the vocabulary, any size, also negative. here we make one word
// out of it:
// 1. words that were just in the text get a bit less
// 2. temperature 0? take the best one, done
// 3. divide by the temperature
// 4. throw out the bad ones (top_k, top_p)
// 5. softmax -> now its chances that add up to 1
// 6. roll the dice

use std::collections::HashSet;

use piramid_core::config::SamplingConfig;
use piramid_core::error::InferenceError;
use rand::rngs::{StdRng, SysRng};
use rand::{RngExt, SeedableRng};

/// Draws tokens for one sequence under one sampling configuration.
#[derive(Debug)]
pub struct Sampler {
    temperature: f32,
    top_p: Option<f32>,
    top_k: Option<usize>,
    repetition_penalty: f32,
    repetition_window: usize,
    rng: StdRng,
    seen: HashSet<u32>,
    candidates: Vec<(u32, f64)>,
    probabilities: Vec<f64>,
}

impl Sampler {
    /// A sampler for the given settings. A seed makes the draws reproducible.
    pub fn new(config: &SamplingConfig) -> Result<Self, InferenceError> {
        config.validate().map_err(InferenceError::InvalidRequest)?;

        Ok(Self {
            temperature: config.temperature,
            top_p: config.top_p,
            top_k: config.top_k,
            repetition_penalty: config.repetition_penalty,
            repetition_window: config.repetition_window,
            rng: build_rng(config.seed)?,
            seen: HashSet::new(),
            candidates: Vec::new(),
            probabilities: Vec::new(),
        })
    }

    /// Choose the next token from logits, rewritten in place by the penalty, given the history.
    pub fn sample(&mut self, logits: &mut [f32], history: &[u32]) -> Result<u32, InferenceError> {
        if logits.is_empty() {
            return Err(InferenceError::Runtime("empty logits".to_string()));
        }
        if u32::try_from(logits.len()).is_err() {
            return Err(InferenceError::Runtime(format!(
                "{} logits exceed the u32 token id range",
                logits.len()
            )));
        }
        self.apply_repetition_penalty(logits, history);
        if self.temperature == 0.0 {
            return argmax(logits)
                .ok_or_else(|| InferenceError::Runtime("every logit is NaN".to_string()));
        }

        self.collect_candidates(logits)?;
        self.keep_top_k();
        self.compute_probabilities();
        self.keep_top_p();
        Ok(self.draw())
    }

    /// Fill candidates with every finite logit, divided by the temperature.
    fn collect_candidates(&mut self, logits: &[f32]) -> Result<(), InferenceError> {
        let temperature = f64::from(self.temperature);
        self.candidates.clear();
        for (token, logit) in logits.iter().enumerate() {
            if logit.is_finite() {
                // temperature 0.5 -> scores 2 and 1 become 4 and 2, the gap gets bigger, the best
                // one wins more often. temperature 2 -> 1 and 0.5, now its almost equal.
                self.candidates
                    .push((token_id(token), f64::from(*logit) / temperature));
            }
        }
        if self.candidates.is_empty() {
            return Err(InferenceError::Runtime(
                "every logit is non-finite".to_string(),
            ));
        }
        Ok(())
    }

    /// Drop all but the top_k best candidates and sort the rest, best first.
    fn keep_top_k(&mut self) {
        let descending = |a: &(u32, f64), b: &(u32, f64)| b.1.total_cmp(&a.1);
        if let Some(k) = self.top_k.filter(|&k| k < self.candidates.len()) {
            // we only want the best k in front, in any order. sorting all 150000 words for that
            // would be a waste.
            self.candidates.select_nth_unstable_by(k - 1, descending);
            self.candidates.truncate(k);
        }
        self.candidates.sort_unstable_by(descending);
    }

    /// Softmax: turn the scores of the candidates into chances that add up to 1.
    fn compute_probabilities(&mut self) {
        let max = self.candidates[0].1;
        self.probabilities.clear();
        // minus max first, because exp(800) is infinity. now the biggest is exp(0) = 1, and the
        // result after dividing is the same.
        self.probabilities
            .extend(self.candidates.iter().map(|(_, score)| (score - max).exp()));
        divide_by_sum(&mut self.probabilities);
    }

    /// Keep the best candidates until their chances reach top_p, and scale those back to 1.
    fn keep_top_p(&mut self) {
        let Some(top_p) = self.top_p else {
            return;
        };
        let mut cumulative = 0.0f64;
        for (index, probability) in self.probabilities.iter().enumerate() {
            cumulative += probability;
            if cumulative >= f64::from(top_p) {
                self.probabilities.truncate(index + 1);
                break;
            }
        }
        divide_by_sum(&mut self.probabilities);
    }

    // put all chances next to each other on a line from 0 to 1 and throw a dart. big chance = big
    // piece = more likely to be hit.
    /// Choose one candidate at random by its chance.
    fn draw(&mut self) -> u32 {
        let dart: f64 = self.rng.random();
        let mut cumulative = 0.0f64;
        for ((token, _), probability) in self.candidates.iter().zip(&self.probabilities) {
            cumulative += probability;
            if dart < cumulative {
                return *token;
            }
        }
        // rounding can leave the sum a hair under 1, so a dart at the very end hits the last one.
        self.candidates[self.probabilities.len() - 1].0
    }

    /// Lower the logits of tokens seen in the last repetition_window tokens of the history.
    fn apply_repetition_penalty(&mut self, logits: &mut [f32], history: &[u32]) {
        if self.repetition_penalty == 1.0 || self.repetition_window == 0 {
            return;
        }
        let penalty = self.repetition_penalty;
        let start = history.len().saturating_sub(self.repetition_window);
        self.seen.clear();
        for &token in &history[start..] {
            if !self.seen.insert(token) {
                continue;
            }
            if let Some(logit) = logits.get_mut(token as usize) {
                // why two cases? we always want to go down. 4 / 1.2 is smaller, ok. but -4 / 1.2
                // is -3.3, thats bigger! so negative ones we multiply.
                if *logit > 0.0 {
                    *logit /= penalty;
                } else {
                    *logit *= penalty;
                }
            }
        }
    }
}

/// A generator that repeats for the same seed, or a random one without a seed.
fn build_rng(seed: Option<u64>) -> Result<StdRng, InferenceError> {
    let Some(seed) = seed else {
        return StdRng::try_from_rng(&mut SysRng).map_err(|_| {
            InferenceError::InvalidRequest("Failed to initialize system RNG".to_string())
        });
    };
    let mut seed_bytes = [0u8; 32];
    seed_bytes[..8].copy_from_slice(&seed.to_le_bytes());
    Ok(StdRng::from_seed(seed_bytes))
}

/// Scale values so they add up to 1.
fn divide_by_sum(values: &mut [f64]) {
    let sum: f64 = values.iter().sum();
    for value in values {
        *value /= sum;
    }
}

/// Index of the largest logit that is not NaN, first on a tie; None when every logit is NaN.
fn argmax(logits: &[f32]) -> Option<u32> {
    let mut best: Option<(usize, f32)> = None;
    for (index, &logit) in logits.iter().enumerate() {
        if logit.is_nan() {
            continue;
        }
        if best.is_none_or(|(_, top)| logit > top) {
            best = Some((index, logit));
        }
    }
    best.map(|(index, _)| token_id(index))
}

/// A logit index as a token id. Callers check the logits fit the u32 range.
fn token_id(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}
