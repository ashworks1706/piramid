//! Query execution: scores the query against every stored vector, or against the rows of the
//! partitions nearest it, and keeps the best k that match.

// one search:
// 1. score the query against the rows (all of them, or only the nearest partitions)
// 2. keep the k best on the way, never sort everything
// 3. only for these k, read the document from the file
//
// so for k = 5 in a million documents its a million small multiplications but only 5 reads.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::resident::Partitions;
use crate::storage::vectors::{VectorReader, VectorSlab};
use piramid_core::error::{Result, StorageError};
use piramid_core::metadata::{Filter, Metadata};
use piramid_core::Document;
use piramid_core::Hit;
use piramid_hardware::compute::{strategies::for_mode, DistanceKernels, ExecutionMode, Metric};
use uuid::Uuid;

/// Rows scored per batch call when the vectors have to be gathered.
const CHUNK: usize = 1024;

/// Per-query options.
#[derive(Debug, Clone, Copy)]
pub struct SearchParams<'a> {
    /// Strategy to score with. Auto resolves as [for_mode] resolves it.
    pub mode: ExecutionMode,
    /// Metadata predicate every hit satisfies.
    pub filter: Option<&'a Filter>,
    /// Partitions scored when the target is partitioned and trained. The configured nprobe when
    /// None.
    pub nprobe: Option<usize>,
    /// Lowest score a hit may have.
    pub min_score: Option<f32>,
}

impl Default for SearchParams<'_> {
    fn default() -> Self {
        Self {
            mode: ExecutionMode::Auto,
            filter: None,
            nprobe: None,
            min_score: None,
        }
    }
}

/// What a search runs against, as borrowed views.
pub struct SearchTarget<'a> {
    /// Every stored vector.
    pub vectors: &'a dyn VectorReader,
    /// The metadata of every stored document, for filter evaluation.
    pub metadata: &'a HashMap<Uuid, Metadata>,
    /// The partitions of the rows of vectors. None scores every vector.
    pub partitions: Option<&'a Partitions>,
}

/// The k best hits for query under metric among matching documents at or above min_score, best
/// first. Trained partitions limit the candidates to the rows of the nprobe nearest partitions.
pub fn search(
    target: &SearchTarget<'_>,
    query: &[f32],
    k: usize,
    metric: Metric,
    params: SearchParams<'_>,
    resolve: &(dyn Fn(&Uuid) -> Result<Option<Document>> + Sync),
) -> Result<Vec<Hit>> {
    let kernels = for_mode(params.mode)?;
    let Some(dim) = target.vectors.dim() else {
        return Ok(Vec::new());
    };
    if k == 0 {
        return Ok(Vec::new());
    }
    piramid_core::validation::validate_dimensions(query, dim)?;

    let mut top = TopK::new(
        k,
        target.vectors.len(),
        target.metadata,
        params.filter,
        params.min_score,
    );
    let trained = target
        .partitions
        .filter(|partitions| partitions.nlist().is_some());
    // three ways, from the best to the worst case:
    // trained partitions -> only the rows of the nearest ones
    // no partitions but one block -> score everything in a single call
    // no block at all -> collect the rows in pieces of 1024 and score piece by piece
    match (trained, target.vectors.as_slab()) {
        (Some(partitions), Some(slab)) => {
            let nprobe = params.nprobe.unwrap_or(partitions.config().nprobe);
            let lists = partitions.nearest_lists(query, nprobe, kernels)?;
            let rows = lists
                .iter()
                .flat_map(|list| partitions.list(*list).iter().copied());
            score_rows(query, &slab, rows, metric, kernels, &mut top)?;
        }
        (None, Some(slab)) => {
            let mut scores = vec![0.0; slab.rows()];
            score(query, slab.data, slab.dim, &mut scores, metric, kernels)?;
            for ((id, live), score) in slab.ids.iter().zip(slab.live).zip(scores) {
                if *live {
                    top.offer(*id, score);
                }
            }
        }
        (_, None) => {
            let rows = CHUNK.min(target.vectors.len());
            let mut ids: Vec<Uuid> = Vec::with_capacity(rows);
            let mut block = vec![0.0; rows * dim];
            let mut out = vec![0.0; rows];
            // here the filter comes first, because collecting a row costs a copy. above its the
            // other way around: scoring is almost free there, so score all and filter only the
            // good ones.
            let mut matching = target
                .vectors
                .iter()
                .map(|(id, _)| id)
                .filter(|id| matches(target.metadata, params.filter, id))
                .peekable();
            while matching.peek().is_some() {
                ids.clear();
                ids.extend(matching.by_ref().take(CHUNK));
                let block = &mut block[..ids.len() * dim];
                let out = &mut out[..ids.len()];
                target.vectors.gather_into(&ids, block).ok_or_else(|| {
                    StorageError::CorruptedData("a stored id has no resident vector".to_string())
                })?;
                score(query, block, dim, out, metric, kernels)?;
                for (id, score) in ids.iter().zip(out.iter()) {
                    top.offer_matching(*id, *score);
                }
            }
        }
    }

    top.into_ranked()
        .into_iter()
        .map(|candidate| {
            let document = resolve(&candidate.id)?.ok_or_else(|| {
                StorageError::CorruptedData(format!(
                    "ranked document {} is not in the record store",
                    candidate.id
                ))
            })?;
            Ok(Hit {
                score: candidate.score,
                document,
            })
        })
        .collect()
}

/// Runs [search] for each query, in parallel when parallel is set, results in query order.
pub fn search_batch(
    target: &SearchTarget<'_>,
    queries: &[Vec<f32>],
    k: usize,
    metric: Metric,
    params: SearchParams<'_>,
    parallel: bool,
    resolve: &(dyn Fn(&Uuid) -> Result<Option<Document>> + Sync),
) -> Result<Vec<Vec<Hit>>> {
    if parallel {
        use rayon::prelude::*;
        queries
            .par_iter()
            .map(|query| search(target, query, k, metric, params, resolve))
            .collect()
    } else {
        queries
            .iter()
            .map(|query| search(target, query, k, metric, params, resolve))
            .collect()
    }
}

/// Scores query against the given rows of slab, one gathered block of rows at a time.
fn score_rows(
    query: &[f32],
    slab: &VectorSlab<'_>,
    rows: impl Iterator<Item = u32>,
    metric: Metric,
    kernels: &dyn DistanceKernels,
    top: &mut TopK<'_>,
) -> Result<()> {
    let dim = slab.dim;
    let mut ordinals: Vec<u32> = Vec::with_capacity(CHUNK);
    let mut block = Vec::with_capacity(CHUNK * dim);
    let mut out = vec![0.0; CHUNK];
    let mut rows = rows.peekable();
    while rows.peek().is_some() {
        ordinals.clear();
        ordinals.extend(rows.by_ref().take(CHUNK));
        block.clear();
        for ordinal in &ordinals {
            let start = *ordinal as usize * dim;
            let row = slab.data.get(start..start + dim).ok_or_else(|| {
                StorageError::CorruptedData(format!("partition row {ordinal} is past the slab"))
            })?;
            block.extend_from_slice(row);
        }
        let out = &mut out[..ordinals.len()];
        score(query, &block, dim, out, metric, kernels)?;
        for (ordinal, score) in ordinals.iter().zip(out.iter()) {
            top.offer(slab.ids[*ordinal as usize], *score);
        }
    }
    Ok(())
}

fn score(
    query: &[f32],
    rows: &[f32],
    dim: usize,
    out: &mut [f32],
    metric: Metric,
    kernels: &dyn DistanceKernels,
) -> Result<()> {
    Ok(metric.calculate_batch(query, rows, dim, out, kernels)?)
}

/// Whether the document id satisfies filter. A document with no metadata entry does not.
fn matches(metadata: &HashMap<Uuid, Metadata>, filter: Option<&Filter>, id: &Uuid) -> bool {
    match filter {
        None => true,
        Some(filter) => metadata
            .get(id)
            .is_some_and(|metadata| filter.matches(metadata)),
    }
}

// its upside down on purpose. a BinaryHeap always gives you the biggest one, but we want to have
// the worst one on top. so we say: worse = bigger. the id is only for ties, so the same search
// always gives the same order.
/// A scored id. Ordered so the greater candidate is the worse one: lower score, then higher id.
#[derive(Clone, Copy)]
struct Candidate {
    score: f32,
    id: Uuid,
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Candidate {}

// like a high score list with 10 places. a new score only has to beat number 10. if it does,
// number 10 is out. so we never have more than k things in memory.
/// The best k matching candidates offered so far, with the worst of them on top of the heap.
struct TopK<'a> {
    k: usize,
    heap: BinaryHeap<Candidate>,
    metadata: &'a HashMap<Uuid, Metadata>,
    filter: Option<&'a Filter>,
    min_score: Option<f32>,
}

impl<'a> TopK<'a> {
    /// An empty top k over at most stored candidates.
    fn new(
        k: usize,
        stored: usize,
        metadata: &'a HashMap<Uuid, Metadata>,
        filter: Option<&'a Filter>,
        min_score: Option<f32>,
    ) -> Self {
        Self {
            k,
            heap: BinaryHeap::with_capacity(k.min(stored)),
            metadata,
            filter,
            min_score,
        }
    }

    // first the cheap question (is the score good enough?), then the filter. most rows are
    // already out after the first one.
    /// Whether a candidate would enter the current top k, before the filter is consulted.
    fn improves(&self, candidate: &Candidate) -> bool {
        if candidate.score.is_nan()
            || self
                .min_score
                .is_some_and(|min_score| candidate.score < min_score)
        {
            return false;
        }
        self.heap.len() < self.k || self.heap.peek().is_some_and(|worst| candidate < worst)
    }

    /// Offer a candidate that has not been checked against the filter.
    fn offer(&mut self, id: Uuid, score: f32) {
        let candidate = Candidate { score, id };
        if self.improves(&candidate) && matches(self.metadata, self.filter, &id) {
            self.push(candidate);
        }
    }

    /// Offer a candidate already known to satisfy the filter.
    fn offer_matching(&mut self, id: Uuid, score: f32) {
        let candidate = Candidate { score, id };
        if self.improves(&candidate) {
            self.push(candidate);
        }
    }

    fn push(&mut self, candidate: Candidate) {
        if self.heap.len() == self.k {
            self.heap.pop();
        }
        self.heap.push(candidate);
    }

    /// The kept candidates, best first.
    fn into_ranked(self) -> Vec<Candidate> {
        self.heap.into_sorted_vec()
    }
}
