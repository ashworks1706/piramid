//! The kernel contract every execution strategy implements; batch methods take a row-major slab.

use crate::compute::error::{ComputeError, ComputeResult};
use crate::compute::mode::ExecutionMode;

// why does the batch version take one flat &[f32] and not a list of vectors? think of 1000
// vectors with 768 numbers each. as Vec<Vec<f32>> they sit in 1000 different places in memory,
// and for the gpu we would have to collect them all first. flat, its one block -> one copy. row 5
// is just the numbers from 5 * 768 to 6 * 768.
//
// and out comes from the caller, so the same buffer can be used again for the next query.
/// Distance and similarity kernels for one execution strategy.
pub trait DistanceKernels: Send + Sync {
    /// The execution mode this strategy serves.
    fn mode(&self) -> ExecutionMode;

    /// Stable name for logs, metrics, and error messages.
    fn name(&self) -> &'static str;

    /// Whether this strategy can run on this machine.
    fn is_available(&self) -> bool;

    /// Cosine similarity of two equal-length vectors. NaN when either vector has zero magnitude.
    fn cosine(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32>;

    /// Inner product of two equal-length vectors.
    fn dot(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32>;

    /// L2 distance between two equal-length vectors.
    fn euclidean(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32>;

    /// Squared L2 distance, skipping the final sqrt.
    fn euclidean_squared(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32>;

    /// Score query against every row of the row-major candidates slab.
    fn cosine_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()>;

    /// Inner product of query against every row of the candidates slab.
    fn dot_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()>;

    /// L2 distance from query to every row of the candidates slab.
    fn euclidean_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()>;
}

/// Validate that the two operands of a pairwise kernel have the same length.
pub fn check_pair_shape(a: &[f32], b: &[f32]) -> ComputeResult<()> {
    if a.len() == b.len() {
        Ok(())
    } else {
        Err(ComputeError::ShapeMismatch {
            expected: a.len(),
            got: b.len(),
        })
    }
}

// check it once at the door. after that the loops can trust the sizes, and on the gpu that really
// matters, because there a wrong size doesnt panic nicely, it reads somebody elses memory.
/// Validate the slab and out shape shared by every batch kernel; returns the row count.
pub fn check_batch_shape(
    query: &[f32],
    candidates: &[f32],
    dim: usize,
    out: &[f32],
) -> ComputeResult<usize> {
    if dim == 0 {
        return Err(ComputeError::ShapeMismatch {
            expected: 1,
            got: 0,
        });
    }
    if query.len() != dim {
        return Err(ComputeError::ShapeMismatch {
            expected: dim,
            got: query.len(),
        });
    }
    if !candidates.len().is_multiple_of(dim) {
        return Err(ComputeError::ShapeMismatch {
            expected: candidates.len().next_multiple_of(dim),
            got: candidates.len(),
        });
    }
    let rows = candidates.len() / dim;
    if out.len() != rows {
        return Err(ComputeError::ShapeMismatch {
            expected: rows,
            got: out.len(),
        });
    }
    Ok(rows)
}
