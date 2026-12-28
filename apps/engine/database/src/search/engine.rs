//! Query execution: scores the query against every stored vector, or against the rows of the
//! partitions nearest it, and keeps the best k that match.

// one search:
// 1. score the query against the rows (all of them, or only the nearest partitions)
// 2. keep the k best on the way, never sort everything
// 3. only for these k, read the document from the file
//
// so for k = 5 in a million documents its a million small multiplications but only 5 reads.

use std::collections::HashMap;

use piramid_core::error::{Result, StorageError};
use piramid_core::metadata::{Filter, Metadata};
use piramid_core::{Document, Hit};
use piramid_hardware::compute::strategies::for_mode;
use piramid_hardware::compute::{ExecutionMode, Metric};
use uuid::Uuid;

use crate::resident::Partitions;
use crate::scorer::Scorer;
use crate::search::top_k::{matches_filter, Candidate, TopK};
use crate::storage::vectors::{VectorReader, VectorSlab};

/// Rows scored per batch call when the vectors have to be gathered.
const ROWS_PER_BLOCK: usize = 1024;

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

    let scorer = Scorer {
        metric,
        dim,
        kernels,
    };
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
            score_nearest_partitions(&scorer, query, partitions, nprobe, &slab, &mut top)?;
        }
        (None, Some(slab)) => score_whole_slab(&scorer, query, &slab, &mut top)?,
        (_, None) => score_gathered_rows(&scorer, query, target, params.filter, &mut top)?,
    }

    top.into_ranked()
        .into_iter()
        .map(|candidate| load_hit(candidate, resolve))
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

/// Score the rows of the nprobe partitions nearest the query, one gathered block at a time.
fn score_nearest_partitions(
    scorer: &Scorer<'_>,
    query: &[f32],
    partitions: &Partitions,
    nprobe: usize,
    slab: &VectorSlab<'_>,
    top: &mut TopK<'_>,
) -> Result<()> {
    let lists = partitions.nearest_lists(query, nprobe, scorer.kernels)?;
    let ordinals: Vec<u32> = lists
        .iter()
        .flat_map(|list| partitions.list(*list).iter().copied())
        .collect();

    let mut block = Vec::with_capacity(ROWS_PER_BLOCK * scorer.dim);
    let mut scores = vec![0.0; ROWS_PER_BLOCK];
    for ordinals in ordinals.chunks(ROWS_PER_BLOCK) {
        block.clear();
        for ordinal in ordinals {
            block.extend_from_slice(slab_row(slab, *ordinal)?);
        }
        let scores = &mut scores[..ordinals.len()];
        scorer.score(query, &block, scores)?;
        for (ordinal, score) in ordinals.iter().zip(scores.iter()) {
            top.offer(slab.ids[*ordinal as usize], *score);
        }
    }
    Ok(())
}

/// The vector in a row of the slab, or an error when a partition names a row past its end.
fn slab_row<'a>(slab: &VectorSlab<'a>, ordinal: u32) -> Result<&'a [f32]> {
    let start = ordinal as usize * slab.dim;
    slab.data.get(start..start + slab.dim).ok_or_else(|| {
        StorageError::CorruptedData(format!("partition row {ordinal} is past the slab")).into()
    })
}

/// Score every row of the slab in one call, holes included, and offer the live ones.
fn score_whole_slab(
    scorer: &Scorer<'_>,
    query: &[f32],
    slab: &VectorSlab<'_>,
    top: &mut TopK<'_>,
) -> Result<()> {
    let mut scores = vec![0.0; slab.rows()];
    scorer.score(query, slab.data, &mut scores)?;
    for (row, score) in scores.into_iter().enumerate() {
        if slab.live[row] {
            top.offer(slab.ids[row], score);
        }
    }
    Ok(())
}

// here the filter comes first, because collecting a row costs a copy. with a slab its the other
// way around: scoring is almost free there, so score all and filter only the good ones.
/// Score the rows that pass the filter when the vectors are not one buffer, copying them block by
/// block.
fn score_gathered_rows(
    scorer: &Scorer<'_>,
    query: &[f32],
    target: &SearchTarget<'_>,
    filter: Option<&Filter>,
    top: &mut TopK<'_>,
) -> Result<()> {
    let matching_ids: Vec<Uuid> = target
        .vectors
        .iter()
        .map(|(id, _)| id)
        .filter(|id| matches_filter(target.metadata, filter, id))
        .collect();

    let block_rows = ROWS_PER_BLOCK.min(matching_ids.len());
    let mut block = vec![0.0; block_rows * scorer.dim];
    let mut scores = vec![0.0; block_rows];
    for ids in matching_ids.chunks(ROWS_PER_BLOCK) {
        let block = &mut block[..ids.len() * scorer.dim];
        let scores = &mut scores[..ids.len()];
        target.vectors.gather_into(ids, block).ok_or_else(|| {
            StorageError::CorruptedData("a stored id has no resident vector".to_string())
        })?;
        scorer.score(query, block, scores)?;
        for (id, score) in ids.iter().zip(scores.iter()) {
            top.offer_matching(*id, *score);
        }
    }
    Ok(())
}

/// Read the document of a ranked candidate.
fn load_hit(
    candidate: Candidate,
    resolve: &(dyn Fn(&Uuid) -> Result<Option<Document>> + Sync),
) -> Result<Hit> {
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
}
