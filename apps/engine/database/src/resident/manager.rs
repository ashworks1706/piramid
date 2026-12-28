//! What a collection keeps in memory: vectors, metadata and partitions, changed together.

use std::collections::HashMap;

use piramid_core::error::{Result, SearchError};
use piramid_core::metadata::Metadata;
use uuid::Uuid;

use super::{MetadataStore, Partitions, VectorStore};
use crate::storage::vectors::{VectorReader, VectorSlab};

// vector, metadata and partition of a document belong together. so everybody goes through here,
// and it can never happen that the vector is gone but its row is still in a partition.
/// The resident state of one collection: a [VectorStore] and [MetadataStore] with matching entries,
/// and the [Partitions] of its rows when the collection has an ivf index.
#[derive(Default)]
pub struct ResidentManager {
    vectors: VectorStore,
    metadata: MetadataStore,
    partitions: Option<Partitions>,
}

impl ResidentManager {
    /// Empty vector and metadata stores, with no partitions.
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty vector and metadata stores whose rows are kept grouped in partitions.
    pub fn with_partitions(partitions: Partitions) -> Self {
        Self {
            partitions: Some(partitions),
            ..Self::default()
        }
    }

    /// The resident vector store, as a [VectorReader].
    pub fn vector_reader(&self) -> &dyn VectorReader {
        &self.vectors
    }

    /// The metadata of every live document, keyed by id.
    pub fn metadata(&self) -> &HashMap<Uuid, Metadata> {
        self.metadata.entries()
    }

    /// The partitions of the rows. None for a collection with an exact index.
    pub fn partitions(&self) -> Option<&Partitions> {
        self.partitions.as_ref()
    }

    /// The partitions of the rows, mutably. None for a collection with an exact index.
    pub fn partitions_mut(&mut self) -> Option<&mut Partitions> {
        self.partitions.as_mut()
    }

    /// Insert or replace the resident vector for id, and place its row in a partition.
    pub fn put_vector(&mut self, id: Uuid, vector: &[f32]) -> Result<()> {
        let ordinal = self.vectors.put(id, vector)?;
        if let Some(partitions) = &mut self.partitions {
            partitions.assign(ordinal, vector)?;
        }
        Ok(())
    }

    /// Insert or replace the resident metadata for id.
    pub fn put_metadata(&mut self, id: Uuid, metadata: Metadata) {
        self.metadata.put(id, metadata);
    }

    /// Drop the vector, the metadata and the partition entry of id.
    pub fn remove(&mut self, id: &Uuid) {
        if let Some(ordinal) = self.vectors.remove(id) {
            if let Some(partitions) = &mut self.partitions {
                partitions.remove(ordinal);
            }
        }
        self.metadata.remove(id);
    }

    /// Whether the partitions are untrained and the live count has reached train_after.
    pub fn ivf_due(&self) -> bool {
        self.partitions
            .as_ref()
            .is_some_and(|partitions| partitions.due(self.vectors.len()))
    }

    /// Train the partitions over every live row, with the nlist the ivf settings give the live
    /// count. Does nothing for a collection with an exact index.
    pub fn train_ivf(&mut self) -> Result<()> {
        let live = self.vectors.len();
        let Some(partitions) = &mut self.partitions else {
            return Ok(());
        };
        let nlist = partitions.config().nlist_for(live);
        let Some(slab) = self.vectors.as_slab() else {
            return Err(SearchError::TooFewToTrain { nlist, live }.into());
        };
        partitions.train(&slab, nlist)
    }

    /// Approximate bytes held by the vector store, the metadata store and the partitions.
    pub fn memory_usage_bytes(&self) -> usize {
        self.vectors.memory_usage_bytes()
            + self.metadata.memory_usage_bytes()
            + self
                .partitions
                .as_ref()
                .map_or(0, Partitions::memory_usage_bytes)
    }
}

// dont remove one because "the trait already has a default". the default of as_slab says None, so
// search would still work, just on the slow path, and nobody would tell us.
/// Forwards every method of the trait to the store.
impl VectorReader for ResidentManager {
    fn get(&self, id: &Uuid) -> Option<&[f32]> {
        self.vectors.get(id)
    }

    fn iter<'a>(&'a self) -> Box<dyn Iterator<Item = (Uuid, &'a [f32])> + 'a> {
        self.vectors.iter()
    }

    fn len(&self) -> usize {
        self.vectors.len()
    }

    fn dim(&self) -> Option<usize> {
        VectorReader::dim(&self.vectors)
    }

    fn as_slab(&self) -> Option<VectorSlab<'_>> {
        self.vectors.as_slab()
    }

    fn gather_into(&self, ids: &[Uuid], out: &mut [f32]) -> Option<()> {
        self.vectors.gather_into(ids, out)
    }
}
