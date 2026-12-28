//! Keeping the k best candidates of a search while the scores come in.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use piramid_core::metadata::{Filter, Metadata};
use uuid::Uuid;

/// Whether the document id satisfies filter. A document with no metadata entry does not.
pub(super) fn matches_filter(
    metadata: &HashMap<Uuid, Metadata>,
    filter: Option<&Filter>,
    id: &Uuid,
) -> bool {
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
pub(super) struct Candidate {
    pub score: f32,
    pub id: Uuid,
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
pub(super) struct TopK<'a> {
    k: usize,
    heap: BinaryHeap<Candidate>,
    metadata: &'a HashMap<Uuid, Metadata>,
    filter: Option<&'a Filter>,
    min_score: Option<f32>,
}

impl<'a> TopK<'a> {
    /// An empty top k over at most stored candidates.
    pub fn new(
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
        if candidate.score.is_nan() {
            return false;
        }
        if self
            .min_score
            .is_some_and(|min_score| candidate.score < min_score)
        {
            return false;
        }
        let has_room = self.heap.len() < self.k;
        has_room || self.heap.peek().is_some_and(|worst| candidate < worst)
    }

    /// Offer a candidate that has not been checked against the filter.
    pub fn offer(&mut self, id: Uuid, score: f32) {
        let candidate = Candidate { score, id };
        if self.improves(&candidate) && matches_filter(self.metadata, self.filter, &id) {
            self.push(candidate);
        }
    }

    /// Offer a candidate already known to satisfy the filter.
    pub fn offer_matching(&mut self, id: Uuid, score: f32) {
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
    pub fn into_ranked(self) -> Vec<Candidate> {
        self.heap.into_sorted_vec()
    }
}
