//! K-means: finding the centroids that a collection's rows group around.

// k-means is two steps in a loop:
// 1. every row goes to its nearest centroid
// 2. every centroid moves to the middle of its rows
// until nobody changes the group anymore, or we had enough rounds.

use piramid_core::error::Result;
use piramid_hardware::compute::Metric;

use crate::scorer::Scorer;
use crate::storage::vectors::VectorSlab;

// to find out where the groups are you dont need every row, a part of them shows the same
// picture.
/// Rows sampled per centroid when training.
const SAMPLE_PER_CENTROID: usize = 256;

// every 10th row for example, and not the first ones. the first ones could all be from the same
// document.
/// Live rows of slab, at most nlist * SAMPLE_PER_CENTROID of them at an even stride, row-major.
pub(super) fn sample_rows(slab: &VectorSlab<'_>, nlist: usize) -> Vec<f32> {
    let live: Vec<usize> = (0..slab.rows()).filter(|row| slab.live[*row]).collect();
    let max_rows = nlist.saturating_mul(SAMPLE_PER_CENTROID).max(1);
    let stride = live.len().div_ceil(max_rows).max(1);
    let mut sample = Vec::with_capacity(live.len().div_ceil(stride) * slab.dim);
    for row in live.iter().step_by(stride) {
        sample.extend_from_slice(&slab.data[row * slab.dim..(row + 1) * slab.dim]);
    }
    sample
}

/// Lloyd's algorithm over rows from farthest-first seeds, stopping when no row changes centroid.
/// Returns nlist centroids, row-major.
pub(super) fn train(
    rows: &[f32],
    nlist: usize,
    max_iterations: usize,
    scorer: &Scorer<'_>,
) -> Result<Vec<f32>> {
    let mut centroids = farthest_first_seeds(rows, nlist, scorer)?;
    let mut assignment: Vec<u32> = Vec::new();
    for _ in 0..max_iterations {
        let next = nearest_centroids(&centroids, rows, scorer)?;
        if next == assignment {
            break;
        }
        move_to_average(&mut centroids, rows, &next, scorer);
        assignment = next;
    }
    Ok(centroids)
}

/// For each row of rows, the index of its most similar centroid.
pub(super) fn nearest_centroids(
    centroids: &[f32],
    rows: &[f32],
    scorer: &Scorer<'_>,
) -> Result<Vec<u32>> {
    let count = rows.len() / scorer.dim;
    let mut nearest = vec![0u32; count];
    let mut best_scores = vec![f32::NEG_INFINITY; count];
    let mut scores = vec![0.0; count];
    // looks like the wrong way around, right? you would think: for every row, go through the
    // centroids. but there are maybe 100 centroids and 25000 rows, and our kernels are good at
    // "one against very many". so its 100 big calls and not 25000 tiny ones.
    for (index, centroid) in centroids.chunks_exact(scorer.dim).enumerate() {
        scorer.score(centroid, rows, &mut scores)?;
        for (row, score) in scores.iter().enumerate() {
            if *score > best_scores[row] {
                best_scores[row] = *score;
                nearest[row] = index as u32;
            }
        }
    }
    Ok(nearest)
}

// k-means is only as good as where it starts. two starting points next to each other fight over
// the same group, and another group gets nobody. so: take one, then always the row that is the
// farthest from all we already have.
/// The nlist rows chosen by farthest-first traversal from the first row: each next seed is the row
/// least similar to every seed chosen so far.
fn farthest_first_seeds(rows: &[f32], nlist: usize, scorer: &Scorer<'_>) -> Result<Vec<f32>> {
    let dim = scorer.dim;
    let count = rows.len() / dim;
    let mut seeds = Vec::with_capacity(nlist * dim);
    // for every row, how similar it is to the seed that is closest to it.
    let mut closest = vec![f32::NEG_INFINITY; count];
    let mut scores = vec![0.0; count];
    let mut next = 0;
    for _ in 0..nlist {
        let seed = &rows[next * dim..(next + 1) * dim];
        seeds.extend_from_slice(seed);
        scorer.score(seed, rows, &mut scores)?;
        for (closest, score) in closest.iter_mut().zip(&scores) {
            if *score > *closest {
                *closest = *score;
            }
        }
        next = (0..count)
            .filter(|row| !closest[*row].is_nan())
            .min_by(|a, b| closest[*a].total_cmp(&closest[*b]))
            .unwrap_or(0);
    }
    Ok(seeds)
}

/// Move every centroid to the average of the rows assigned to it, normalized under cosine. A
/// centroid that loses every row keeps its position.
fn move_to_average(centroids: &mut [f32], rows: &[f32], assignment: &[u32], scorer: &Scorer<'_>) {
    let dim = scorer.dim;
    // f64, because we add thousands of numbers, and with f32 the small ones get lost when the sum
    // is big.
    let mut sums = vec![0.0f64; centroids.len()];
    let mut members = vec![0usize; centroids.len() / dim];
    for (row, list) in rows.chunks_exact(dim).zip(assignment) {
        let list = *list as usize;
        members[list] += 1;
        for (sum, value) in sums[list * dim..(list + 1) * dim].iter_mut().zip(row) {
            *sum += f64::from(*value);
        }
    }

    let averages = sums.chunks_exact(dim).zip(members);
    for (centroid, (sums, members)) in centroids.chunks_exact_mut(dim).zip(averages) {
        if members == 0 {
            continue;
        }
        for (value, sum) in centroid.iter_mut().zip(sums) {
            *value = (*sum / members as f64) as f32;
        }
        if scorer.metric == Metric::Cosine {
            normalize(centroid);
        }
    }
}

// cosine only looks at the direction. the average of many directions is shorter than 1, so pull
// it back to length 1.
fn normalize(vector: &mut [f32]) {
    let length = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if length > 0.0 {
        vector.iter_mut().for_each(|value| *value /= length);
    }
}
