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

use crate::resident::kmeans;
use crate::scorer::Scorer;
use crate::storage::centroids::Centroids;
use crate::storage::vectors::VectorSlab;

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
                let scores = self.centroid_scores(vector, centroids, self.kernels)?;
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
        let data = kmeans::train(
            &kmeans::sample_rows(slab, nlist),
            nlist,
            self.config.max_iterations,
            &self.scorer(slab.dim, self.kernels),
        )?;
        let centroids = Centroids {
            metric: self.metric,
            dim: slab.dim,
            data,
        };
        self.install(centroids, slab)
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
        let scores = self.centroid_scores(query, centroids, kernels)?;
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
    pub fn memory_usage_bytes(&self) -> usize {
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
        let nearest = kmeans::nearest_centroids(
            &centroids.data,
            slab.data,
            &self.scorer(slab.dim, self.kernels),
        )?;
        self.lists = vec![Vec::new(); centroids.nlist()];
        self.slots.clear();
        for (row, list) in nearest.iter().enumerate() {
            if slab.live[row] {
                self.push(crate::resident::ordinal_for_row(row)?, *list as usize);
            }
        }
        self.centroids = Some(centroids);
        Ok(())
    }

    fn scorer<'k>(&self, dim: usize, kernels: &'k dyn DistanceKernels) -> Scorer<'k> {
        Scorer {
            metric: self.metric,
            dim,
            kernels,
        }
    }

    /// How similar vector is to each centroid, in partition order.
    fn centroid_scores(
        &self,
        vector: &[f32],
        centroids: &Centroids,
        kernels: &dyn DistanceKernels,
    ) -> Result<Vec<f32>> {
        let mut scores = vec![0.0; centroids.nlist()];
        self.scorer(centroids.dim, kernels)
            .score(vector, &centroids.data, &mut scores)?;
        Ok(scores)
    }

    /// Append the row at ordinal to a list and remember where it is.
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
