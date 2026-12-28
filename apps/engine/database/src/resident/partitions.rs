//! Inverted-file partitions of the resident rows: centroids, and the rows nearest each centroid.

// IVF, the idea in one picture: you are looking for a book. you dont check all 100000 books in
// the library, you go to the 3 shelves that fit and only look there.
//
// shelf = partition, the sign on the shelf = centroid (the average of all vectors in it).
// 1. train: find nlist good centroids with k-means
// 2. insert: put the row on the shelf with the most similar centroid
// 3. search: compare the query with the centroids first, take the nprobe best shelves, and score
// only the rows in there
//
// the price: if the best hit is on shelf number 4 and you only look at 3, you miss it. more
// nprobe = slower but finds more.

use piramid_core::config::IvfConfig;
use piramid_core::error::{Result, SearchError};
use piramid_hardware::compute::{DistanceKernels, Metric};

use crate::storage::centroids::Centroids;
use crate::storage::vectors::VectorSlab;

// to find out where the groups are you dont need every row, a part of them shows the same
// picture.
/// Rows sampled per centroid when training.
const SAMPLE_PER_CENTROID: usize = 256;

/// The list and position of a row; [Slot::NONE] for a row in no list.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Slot {
    list: u32,
    position: u32,
}

impl Slot {
    const NONE: Slot = Slot {
        list: u32::MAX,
        position: u32::MAX,
    };
}

/// What an inverted-file index holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IvfStats {
    /// Trained partitions. None before training.
    pub nlist: Option<usize>,
    /// Partitions a query scores unless the request names its own.
    pub nprobe: usize,
    /// Live documents at which the partitions are trained.
    pub train_after: usize,
    /// Rows in each partition, in partition order. One entry holding every row before training.
    pub list_sizes: Vec<usize>,
}

/// The rows of a collection grouped under their most similar centroid.
///
/// Before training there is one list holding every row, which a query scores whole.
pub struct Partitions {
    config: IvfConfig,
    metric: Metric,
    kernels: &'static dyn DistanceKernels,
    centroids: Option<Centroids>,
    // only the row numbers, not the vectors. the vectors stay in the one big slab.
    /// Row ordinals of each list.
    lists: Vec<Vec<u32>>,
    // the way back: which shelf is row 17 on, and where? without this a delete would have to
    // search through all the shelves.
    /// The slot of each row, indexed by ordinal.
    slots: Vec<Slot>,
}

impl Partitions {
    /// Empty partitions under config, scored with kernels, over the given trained centroids.
    pub fn new(
        config: IvfConfig,
        metric: Metric,
        kernels: &'static dyn DistanceKernels,
        centroids: Option<Centroids>,
    ) -> Self {
        let lists = vec![Vec::new(); centroids.as_ref().map_or(1, Centroids::nlist)];
        Self {
            config,
            metric,
            kernels,
            centroids,
            lists,
            slots: Vec::new(),
        }
    }

    /// The settings the partitions run with.
    pub fn config(&self) -> &IvfConfig {
        &self.config
    }

    /// The trained centroids. None before training.
    pub fn centroids(&self) -> Option<&Centroids> {
        self.centroids.as_ref()
    }

    /// Trained partitions. None before training.
    pub fn nlist(&self) -> Option<usize> {
        self.centroids.as_ref().map(Centroids::nlist)
    }

    /// Row ordinals of the list at index.
    pub fn list(&self, index: usize) -> &[u32] {
        self.lists.get(index).map_or(&[], Vec::as_slice)
    }

    /// Replace the kernels assignment and training score with.
    pub fn set_kernels(&mut self, kernels: &'static dyn DistanceKernels) {
        self.kernels = kernels;
    }

    /// Whether the partitions are untrained and live has reached train_after.
    pub fn due(&self, live: usize) -> bool {
        self.centroids.is_none() && live >= self.config.train_after
    }

    /// Put the row at ordinal, holding vector, in the list of its most similar centroid.
    pub fn assign(&mut self, ordinal: u32, vector: &[f32]) -> Result<()> {
        self.remove(ordinal);
        let list = match &self.centroids {
            None => 0,
            Some(centroids) => {
                let mut scores = vec![0.0; centroids.nlist()];
                self.metric.calculate_batch(
                    vector,
                    &centroids.data,
                    centroids.dim,
                    &mut scores,
                    self.kernels,
                )?;
                best_index(&scores)
            }
        };
        self.push(ordinal, list);
        Ok(())
    }

    /// Take the row at ordinal out of its list.
    pub fn remove(&mut self, ordinal: u32) {
        let Some(slot) = self.slots.get(ordinal as usize).copied() else {
            return;
        };
        if slot == Slot::NONE {
            return;
        }
        let list = &mut self.lists[slot.list as usize];
        // removing from the middle would move everything behind it. so take the last one and put
        // it in the gap. the order in a list doesnt matter. but now the row that moved has a new
        // position, so tell its slot.
        list.swap_remove(slot.position as usize);
        if let Some(&moved) = list.get(slot.position as usize) {
            self.slots[moved as usize].position = slot.position;
        }
        self.slots[ordinal as usize] = Slot::NONE;
    }

    /// Train nlist centroids over the live rows of slab and regroup every live row under them.
    pub fn train(&mut self, slab: &VectorSlab<'_>, nlist: usize) -> Result<()> {
        let live = slab.live.iter().filter(|live| **live).count();
        if nlist == 0 || live < nlist {
            return Err(SearchError::TooFewToTrain { nlist, live }.into());
        }
        let sample = sample(slab, nlist);
        let data = kmeans(
            &sample,
            slab.dim,
            nlist,
            self.config.max_iterations,
            self.metric,
            self.kernels,
        )?;
        self.install(
            Centroids {
                metric: self.metric,
                dim: slab.dim,
                data,
            },
            slab,
        )
    }

    /// The nprobe lists whose centroids are most similar to query, most similar first.
    pub fn nearest_lists(
        &self,
        query: &[f32],
        nprobe: usize,
        kernels: &dyn DistanceKernels,
    ) -> Result<Vec<usize>> {
        let Some(centroids) = &self.centroids else {
            return Ok(vec![0]);
        };
        let mut scores = vec![0.0; centroids.nlist()];
        self.metric
            .calculate_batch(query, &centroids.data, centroids.dim, &mut scores, kernels)?;
        let mut order: Vec<usize> = (0..scores.len()).collect();
        order.sort_by(|a, b| descending_nan_last(scores[*a], scores[*b]));
        order.truncate(nprobe);
        Ok(order)
    }

    /// Partition counts and sizes.
    pub fn stats(&self) -> IvfStats {
        IvfStats {
            nlist: self.nlist(),
            nprobe: self.config.nprobe,
            train_after: self.config.train_after,
            list_sizes: self.lists.iter().map(Vec::len).collect(),
        }
    }

    /// Resident bytes: the centroids, the lists and the slots.
    pub fn usage_bytes(&self) -> usize {
        self.centroids
            .as_ref()
            .map_or(0, |centroids| centroids.data.len() * size_of::<f32>())
            + self
                .lists
                .iter()
                .map(|list| list.capacity() * size_of::<u32>())
                .sum::<usize>()
            + self.slots.len() * size_of::<Slot>()
    }

    /// Adopt centroids and regroup every live row of slab under them.
    fn install(&mut self, centroids: Centroids, slab: &VectorSlab<'_>) -> Result<()> {
        let mut best = vec![0u32; slab.rows()];
        let mut best_score = vec![0.0; slab.rows()];
        nearest_centroids(
            &centroids.data,
            slab.data,
            slab.dim,
            self.metric,
            self.kernels,
            &mut best,
            &mut best_score,
        )?;
        self.lists = vec![Vec::new(); centroids.nlist()];
        self.slots.clear();
        for (row, list) in best.iter().enumerate() {
            if slab.live[row] {
                self.push(crate::resident::ordinal_for_row(row)?, *list as usize);
            }
        }
        self.centroids = Some(centroids);
        Ok(())
    }

    fn push(&mut self, ordinal: u32, list: usize) {
        let index = ordinal as usize;
        if self.slots.len() <= index {
            self.slots.resize(index + 1, Slot::NONE);
        }
        let rows = &mut self.lists[list];
        self.slots[index] = Slot {
            list: list as u32,
            position: rows.len() as u32,
        };
        rows.push(ordinal);
    }
}

/// Higher scores first, NaN after every number.
fn descending_nan_last(a: f32, b: f32) -> std::cmp::Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => b.total_cmp(&a),
    }
}

/// Index of the highest score, the first on a tie, NaN never chosen over a number.
fn best_index(scores: &[f32]) -> usize {
    let mut best = 0;
    for (index, score) in scores.iter().enumerate() {
        if descending_nan_last(*score, scores[best]).is_lt() {
            best = index;
        }
    }
    best
}

// every 10th row for example, and not the first ones. the first ones could all be from the same
// document.
/// Live rows of slab, at most nlist * SAMPLE_PER_CENTROID of them at an even stride, row-major.
fn sample(slab: &VectorSlab<'_>, nlist: usize) -> Vec<f32> {
    let live: Vec<usize> = (0..slab.rows()).filter(|row| slab.live[*row]).collect();
    let cap = nlist.saturating_mul(SAMPLE_PER_CENTROID).max(1);
    let step = live.len().div_ceil(cap).max(1);
    let mut rows = Vec::with_capacity(live.len().div_ceil(step) * slab.dim);
    for row in live.iter().step_by(step) {
        rows.extend_from_slice(&slab.data[row * slab.dim..(row + 1) * slab.dim]);
    }
    rows
}

/// For each row of rows, the index of its most similar centroid and that similarity.
fn nearest_centroids(
    centroids: &[f32],
    rows: &[f32],
    dim: usize,
    metric: Metric,
    kernels: &dyn DistanceKernels,
    best: &mut [u32],
    best_score: &mut [f32],
) -> Result<()> {
    best.fill(0);
    best_score.fill(f32::NEG_INFINITY);
    let mut scores = vec![0.0; best.len()];
    // looks like the wrong way around, right? you would think: for every row, go through the
    // centroids. but there are maybe 100 centroids and 25000 rows, and our kernels are good at
    // "one against very many". so its 100 big calls and not 25000 tiny ones.
    for (index, centroid) in centroids.chunks_exact(dim).enumerate() {
        metric.calculate_batch(centroid, rows, dim, &mut scores, kernels)?;
        for ((score, best), best_score) in scores
            .iter()
            .zip(best.iter_mut())
            .zip(best_score.iter_mut())
        {
            if *score > *best_score {
                *best_score = *score;
                *best = index as u32;
            }
        }
    }
    Ok(())
}

// k-means is only as good as where it starts. two starting points next to each other fight over
// the same group, and another group gets nobody. so: take one, then always the row that is the
// farthest from all we already have.
/// The nlist rows chosen by farthest-first traversal from the first row: each next seed is the row
/// least similar to every seed chosen so far.
fn seeds(
    rows: &[f32],
    dim: usize,
    nlist: usize,
    metric: Metric,
    kernels: &dyn DistanceKernels,
) -> Result<Vec<f32>> {
    let count = rows.len() / dim;
    let mut seeds = Vec::with_capacity(nlist * dim);
    let mut closest = vec![f32::NEG_INFINITY; count];
    let mut scores = vec![0.0; count];
    let mut next = 0;
    for _ in 0..nlist {
        let seed = &rows[next * dim..(next + 1) * dim];
        seeds.extend_from_slice(seed);
        metric.calculate_batch(seed, rows, dim, &mut scores, kernels)?;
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

// k-means is two steps in a loop:
// 1. every row goes to its nearest centroid
// 2. every centroid moves to the middle of its rows
// until nobody changes the group anymore, or we had enough rounds.
/// Lloyd's algorithm over rows from farthest-first seeds, stopping when no row changes centroid.
/// Under cosine each centroid is normalized. A centroid that loses every row keeps its position.
fn kmeans(
    rows: &[f32],
    dim: usize,
    nlist: usize,
    max_iterations: usize,
    metric: Metric,
    kernels: &dyn DistanceKernels,
) -> Result<Vec<f32>> {
    let count = rows.len() / dim;
    let mut centroids = seeds(rows, dim, nlist, metric, kernels)?;
    let mut assignment = vec![u32::MAX; count];
    let mut next = vec![0u32; count];
    let mut best_score = vec![0.0; count];
    // f64, because we add thousands of numbers, and with f32 the small ones get lost when the sum
    // is big.
    let mut sums = vec![0.0f64; nlist * dim];
    let mut members = vec![0usize; nlist];
    for _ in 0..max_iterations {
        nearest_centroids(
            &centroids,
            rows,
            dim,
            metric,
            kernels,
            &mut next,
            &mut best_score,
        )?;
        if next == assignment {
            break;
        }
        assignment.copy_from_slice(&next);

        sums.fill(0.0);
        members.fill(0);
        for (row, list) in rows.chunks_exact(dim).zip(&assignment) {
            let list = *list as usize;
            members[list] += 1;
            for (sum, value) in sums[list * dim..(list + 1) * dim].iter_mut().zip(row) {
                *sum += f64::from(*value);
            }
        }
        for (list, count) in members.iter().enumerate() {
            if *count == 0 {
                continue;
            }
            let centroid = &mut centroids[list * dim..(list + 1) * dim];
            for (value, sum) in centroid.iter_mut().zip(&sums[list * dim..(list + 1) * dim]) {
                *value = (*sum / *count as f64) as f32;
            }
            // cosine only looks at the direction. the average of many directions is shorter than
            // 1, so pull it back to length 1.
            if metric == Metric::Cosine {
                let norm = centroid
                    .iter()
                    .map(|value| value * value)
                    .sum::<f32>()
                    .sqrt();
                if norm > 0.0 {
                    centroid.iter_mut().for_each(|value| *value /= norm);
                }
            }
        }
    }
    Ok(centroids)
}
