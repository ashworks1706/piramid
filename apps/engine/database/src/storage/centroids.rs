//! The trained inverted-file centroids of a collection, as stored in its ivf sidecar.

use piramid_hardware::compute::Metric;
use serde::{Deserialize, Serialize};

/// Centroids trained over a collection's vectors: nlist rows of dim floats, row-major.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Centroids {
    /// The metric the centroids were trained under.
    pub metric: Metric,
    /// Row width.
    pub dim: usize,
    /// Row-major floats, nlist * dim long.
    pub data: Vec<f32>,
}

impl Centroids {
    /// Number of centroids.
    pub fn nlist(&self) -> usize {
        self.data.len().checked_div(self.dim).unwrap_or(0)
    }
}
