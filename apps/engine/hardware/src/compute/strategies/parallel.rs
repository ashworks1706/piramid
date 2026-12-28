//! Rayon-parallel CPU strategy: batch rows fanned across cores and scored by the SIMD kernels.

// simd on all cores. one row doesnt care about another row, so there is nothing to share and
// nothing to lock, every thread just takes some rows.

use crate::compute::error::ComputeResult;
use crate::compute::kernels::{check_batch_shape, check_pair_shape, DistanceKernels};
use crate::compute::mode::ExecutionMode;
use crate::compute::strategies::rows::score_rows_in_parallel;
use crate::compute::strategies::scalar::cosine_from_parts;
use crate::compute::strategies::simd;

/// Multi-threaded CPU kernels.
#[derive(Debug, Default, Clone, Copy)]
pub struct ParallelStrategy;

impl DistanceKernels for ParallelStrategy {
    fn mode(&self) -> ExecutionMode {
        ExecutionMode::Parallel
    }

    fn name(&self) -> &'static str {
        "parallel"
    }

    fn is_available(&self) -> bool {
        cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
    }

    fn cosine(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        let (dot, norm_b) = simd::dot_and_norm_squared(a, b);
        Ok(cosine_from_parts(dot, simd::norm_squared(a), norm_b))
    }

    fn dot(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        Ok(simd::dot(a, b))
    }

    fn euclidean(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        Ok(simd::euclidean_squared(a, b).sqrt())
    }

    fn euclidean_squared(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        Ok(simd::euclidean_squared(a, b))
    }

    fn cosine_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        check_batch_shape(query, candidates, dim, out)?;
        let norm_query = simd::norm_squared(query);
        score_rows_in_parallel(candidates, dim, out, |row| {
            let (dot, norm_row) = simd::dot_and_norm_squared(query, row);
            cosine_from_parts(dot, norm_query, norm_row)
        });
        Ok(())
    }

    fn dot_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        check_batch_shape(query, candidates, dim, out)?;
        score_rows_in_parallel(candidates, dim, out, |row| simd::dot(query, row));
        Ok(())
    }

    fn euclidean_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        check_batch_shape(query, candidates, dim, out)?;
        score_rows_in_parallel(candidates, dim, out, |row| {
            simd::euclidean_squared(query, row).sqrt()
        });
        Ok(())
    }
}
