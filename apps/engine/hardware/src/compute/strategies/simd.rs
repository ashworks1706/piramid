//! Explicitly vectorized CPU strategy using the f32x8 type from wide.

// same math as scalar.rs, just 8 numbers per step. think of a tray: instead of carrying one cup,
// carry 8.
//
// the pattern is always the same:
// 1. cut the vector in pieces of 8
// 2. add up in 8 separate lanes
// 3. at the end add the 8 lanes together
// 4. what is left over (768 / 8 fits, 100 / 8 leaves 4) goes one by one

use wide::f32x8;

use crate::compute::error::ComputeResult;
use crate::compute::kernels::{check_batch_shape, check_pair_shape, DistanceKernels};
use crate::compute::mode::ExecutionMode;
use crate::compute::strategies::rows::score_rows;
use crate::compute::strategies::scalar::cosine_from_parts;

/// SIMD CPU kernels.
#[derive(Debug, Default, Clone, Copy)]
pub struct SimdStrategy;

/// Numbers handled per step.
const LANES: usize = 8;

/// Load a chunk of [LANES] numbers into a lane vector. Panics on a shorter chunk.
#[inline(always)]
fn load_lanes(chunk: &[f32]) -> f32x8 {
    f32x8::new([
        chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
    ])
}

// the result can be a tiny bit different from scalar. floats are rounded after every plus, so
// adding in a different order gives slightly different rounding. thats normal, not a bug.
/// Add the lanes together into one number.
#[inline(always)]
fn sum_lanes(lanes: f32x8) -> f32 {
    lanes.to_array().iter().sum()
}

// all four functions below read the same way: the *_lanes variable collects 8 sums, then its
// folded into one number, then the numbers that did not fill
// a tray are added one by one.

/// Sum of squares of a vector.
#[inline(always)]
pub(super) fn norm_squared(a: &[f32]) -> f32 {
    let a_chunks = a.chunks_exact(LANES);
    let a_rest = a_chunks.remainder();
    let mut norm_lanes = f32x8::splat(0.0);
    for a_chunk in a_chunks {
        let x = load_lanes(a_chunk);
        norm_lanes += x * x;
    }
    let mut norm = sum_lanes(norm_lanes);
    for &x in a_rest {
        norm += x * x;
    }
    norm
}

/// Inner product of a and b, and the sum of squares of b, in one pass.
#[inline(always)]
pub(super) fn dot_and_norm_squared(a: &[f32], b: &[f32]) -> (f32, f32) {
    let (a_chunks, b_chunks) = (a.chunks_exact(LANES), b.chunks_exact(LANES));
    let (a_rest, b_rest) = (a_chunks.remainder(), b_chunks.remainder());
    let mut dot_lanes = f32x8::splat(0.0);
    let mut norm_lanes = f32x8::splat(0.0);
    for (a_chunk, b_chunk) in a_chunks.zip(b_chunks) {
        let x = load_lanes(a_chunk);
        let y = load_lanes(b_chunk);
        dot_lanes += x * y;
        norm_lanes += y * y;
    }
    let mut dot = sum_lanes(dot_lanes);
    let mut norm_b = sum_lanes(norm_lanes);
    for (&x, &y) in a_rest.iter().zip(b_rest) {
        dot += x * y;
        norm_b += y * y;
    }
    (dot, norm_b)
}

/// Inner product of a and b.
#[inline(always)]
pub(super) fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (a_chunks, b_chunks) = (a.chunks_exact(LANES), b.chunks_exact(LANES));
    let (a_rest, b_rest) = (a_chunks.remainder(), b_chunks.remainder());
    let mut dot_lanes = f32x8::splat(0.0);
    for (a_chunk, b_chunk) in a_chunks.zip(b_chunks) {
        dot_lanes += load_lanes(a_chunk) * load_lanes(b_chunk);
    }
    let mut dot = sum_lanes(dot_lanes);
    for (&x, &y) in a_rest.iter().zip(b_rest) {
        dot += x * y;
    }
    dot
}

/// Squared L2 distance between a and b.
#[inline(always)]
pub(super) fn euclidean_squared(a: &[f32], b: &[f32]) -> f32 {
    let (a_chunks, b_chunks) = (a.chunks_exact(LANES), b.chunks_exact(LANES));
    let (a_rest, b_rest) = (a_chunks.remainder(), b_chunks.remainder());
    let mut distance_lanes = f32x8::splat(0.0);
    for (a_chunk, b_chunk) in a_chunks.zip(b_chunks) {
        let diff = load_lanes(a_chunk) - load_lanes(b_chunk);
        distance_lanes += diff * diff;
    }
    let mut distance = sum_lanes(distance_lanes);
    for (&x, &y) in a_rest.iter().zip(b_rest) {
        let diff = x - y;
        distance += diff * diff;
    }
    distance
}

impl DistanceKernels for SimdStrategy {
    fn mode(&self) -> ExecutionMode {
        ExecutionMode::Simd
    }

    fn name(&self) -> &'static str {
        "simd"
    }

    fn is_available(&self) -> bool {
        cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
    }

    fn cosine(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        let (dot, norm_b) = dot_and_norm_squared(a, b);
        Ok(cosine_from_parts(dot, norm_squared(a), norm_b))
    }

    fn dot(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        Ok(dot(a, b))
    }

    fn euclidean(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        Ok(euclidean_squared(a, b).sqrt())
    }

    fn euclidean_squared(&self, a: &[f32], b: &[f32]) -> ComputeResult<f32> {
        check_pair_shape(a, b)?;
        Ok(euclidean_squared(a, b))
    }

    fn cosine_batch(
        &self,
        query: &[f32],
        candidates: &[f32],
        dim: usize,
        out: &mut [f32],
    ) -> ComputeResult<()> {
        check_batch_shape(query, candidates, dim, out)?;
        let norm_query = norm_squared(query);
        score_rows(candidates, dim, out, |row| {
            let (dot, norm_row) = dot_and_norm_squared(query, row);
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
        score_rows(candidates, dim, out, |row| dot(query, row));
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
        score_rows(candidates, dim, out, |row| {
            euclidean_squared(query, row).sqrt()
        });
        Ok(())
    }
}
