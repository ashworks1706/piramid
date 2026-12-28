//! The row loops the CPU strategies share: walk a slab and write one score per row.

// a slab is one long line of numbers, and every dim numbers are one row. so all batch kernels are
// the same walk: take row, score row, write it in its slot. only the "score row" part changes, so
// thats the function you pass in.

use rayon::prelude::*;

// why a minimum? giving work to a thread also costs something. for 10 small rows the handing out
// takes longer than the math. so a task gets at least 32768 numbers, for 768 wide vectors thats
// about 42 rows.
/// Fewest floats one parallel task scores.
const MIN_TASK_FLOATS: usize = 1 << 15;

/// Fewest rows one parallel task takes at the given row width.
fn min_task_rows(dim: usize) -> usize {
    (MIN_TASK_FLOATS / dim).max(1)
}

/// Write score_row of every dim-wide row into its slot of out, one row after the other.
#[inline(always)]
pub(super) fn score_rows(
    candidates: &[f32],
    dim: usize,
    out: &mut [f32],
    score_row: impl Fn(&[f32]) -> f32,
) {
    for (row, slot) in candidates.chunks_exact(dim).zip(out.iter_mut()) {
        *slot = score_row(row);
    }
}

/// The same as [score_rows], with the rows split across threads.
#[inline(always)]
pub(super) fn score_rows_in_parallel(
    candidates: &[f32],
    dim: usize,
    out: &mut [f32],
    score_row: impl Fn(&[f32]) -> f32 + Send + Sync,
) {
    out.par_iter_mut()
        .zip(candidates.par_chunks_exact(dim))
        .with_min_len(min_task_rows(dim))
        .for_each(|(slot, row)| *slot = score_row(row));
}
