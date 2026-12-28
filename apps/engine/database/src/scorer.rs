//! Scoring one vector against a block of rows, shared by search and by partition training.

use piramid_core::error::Result;
use piramid_core::validation::validate_cosine_magnitude;
use piramid_hardware::compute::{DistanceKernels, Metric};

// metric, width and strategy stay the same for a whole search, only the vector and the rows
// change. so they travel together in here and not as three extra arguments everywhere.
/// The metric, row width and kernels that every call of one search or training run shares.
#[derive(Clone, Copy)]
pub(crate) struct Scorer<'a> {
    /// What to measure.
    pub metric: Metric,
    /// Numbers per row.
    pub dim: usize,
    /// The strategy that does the math.
    pub kernels: &'a dyn DistanceKernels,
}

impl Scorer<'_> {
    /// Write the score of vector against every row of rows into scores.
    pub fn score(&self, vector: &[f32], rows: &[f32], scores: &mut [f32]) -> Result<()> {
        Ok(self
            .metric
            .calculate_batch(vector, rows, self.dim, scores, self.kernels)?)
    }
}

/// Refuse a vector the metric cannot score.
pub(crate) fn validate_scorable(metric: Metric, vector: &[f32]) -> Result<()> {
    match metric {
        Metric::Cosine => validate_cosine_magnitude(vector),
        Metric::Euclidean | Metric::DotProduct => Ok(()),
    }
}
