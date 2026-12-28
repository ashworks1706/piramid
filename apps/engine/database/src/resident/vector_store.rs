//! The resident vector slab every search reads through.

// all vectors in one long row of numbers. to find row 5 with width 768, jump to 5 * 768. thats
// the whole trick, and thats why scoring is fast: the cpu just walks straight through.
//
// what about delete? we could move everything one step to the left, but thats a lot of copying,
// and all the row numbers would change. so we leave a hole, write its number in free, and the
// next insert moves in there.

use std::collections::HashMap;

use piramid_core::error::{Result, StorageError};
use piramid_core::validation::invalid_request;
use uuid::Uuid;

use crate::storage::vectors::{VectorReader, VectorSlab};

/// Every vector of a collection, resident in memory as one contiguous buffer at a fixed stride.
#[derive(Default)]
pub struct VectorStore {
    /// Row-major, dim floats per row. Holes are still allocated and their contents are stale.
    slab: Vec<f32>,
    /// Row width, fixed by the first vector stored.
    dim: Option<usize>,
    /// Id to row.
    ordinals: HashMap<Uuid, u32>,
    /// Row to id, in row order. The entry for a hole is stale; ordinals holds what is live.
    ids: Vec<Uuid>,
    /// Whether each row is live, in row order.
    live: Vec<bool>,
    /// Holes, reused before the slab grows.
    free: Vec<u32>,
}

impl VectorStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Row width, once anything has been stored.
    pub fn dim(&self) -> Option<usize> {
        self.dim
    }

    /// Rows allocated but not live. [VectorReader::as_slab] marks each of them as a hole.
    pub fn holes(&self) -> usize {
        self.free.len()
    }

    /// Inserts or replaces the vector for id and returns its row ordinal; a width other than the
    /// store's stride is an error.
    pub fn put(&mut self, id: Uuid, vector: &[f32]) -> Result<u32> {
        // the first vector decides the width, all the others have to follow.
        let dim = *self.dim.get_or_insert(vector.len());
        if vector.len() != dim {
            return Err(invalid_request(format!(
                "Vector dimension mismatch: collection holds {dim}, got {}",
                vector.len()
            )));
        }
        let ordinal = match self.ordinals.get(&id) {
            Some(existing) => *existing,
            None => self.claim_row(id, dim)?,
        };
        let start = ordinal as usize * dim;
        self.slab[start..start + dim].copy_from_slice(vector);
        Ok(ordinal)
    }

    /// Remove the vector for id, leaving its row as a hole, and return the ordinal it held.
    pub fn remove(&mut self, id: &Uuid) -> Option<u32> {
        let ordinal = self.ordinals.remove(id)?;
        self.live[ordinal as usize] = false;
        self.free.push(ordinal);
        Some(ordinal)
    }

    /// Resident bytes: the slab, the two id maps and the liveness of each row.
    pub fn memory_usage_bytes(&self) -> usize {
        self.slab.len() * std::mem::size_of::<f32>()
            + self.ordinals.len() * (std::mem::size_of::<Uuid>() + std::mem::size_of::<u32>())
            + self.ids.len() * std::mem::size_of::<Uuid>()
            + self.live.len() * std::mem::size_of::<bool>()
    }

    /// A hole if there is one, otherwise a new row at the end.
    fn claim_row(&mut self, id: Uuid, dim: usize) -> Result<u32> {
        let ordinal = match self.free.pop() {
            Some(ordinal) => {
                self.ids[ordinal as usize] = id;
                self.live[ordinal as usize] = true;
                ordinal
            }
            None => {
                let ordinal = ordinal_for_row(self.ids.len())?;
                self.ids.push(id);
                self.live.push(true);
                self.slab.resize(self.slab.len() + dim, 0.0);
                ordinal
            }
        };
        self.ordinals.insert(id, ordinal);
        Ok(ordinal)
    }

    fn row(&self, ordinal: u32, dim: usize) -> &[f32] {
        let start = ordinal as usize * dim;
        &self.slab[start..start + dim]
    }
}

// u32 and not usize, because there is one of these for every row. 4 bytes instead of 8, and 4
// billion rows is enough for one collection.
/// The ordinal of the row at index, or an error when it does not fit in a u32.
pub fn ordinal_for_row(index: usize) -> Result<u32> {
    u32::try_from(index)
        .map_err(|_| StorageError::StorageFull("vector store exceeds u32::MAX rows".into()).into())
}

impl VectorReader for VectorStore {
    fn get(&self, id: &Uuid) -> Option<&[f32]> {
        let dim = self.dim?;
        self.ordinals.get(id).map(|ordinal| self.row(*ordinal, dim))
    }

    fn iter<'a>(&'a self) -> Box<dyn Iterator<Item = (Uuid, &'a [f32])> + 'a> {
        let Some(dim) = self.dim else {
            return Box::new(std::iter::empty());
        };
        Box::new(
            self.ordinals
                .iter()
                .map(move |(id, ordinal)| (*id, self.row(*ordinal, dim))),
        )
    }

    fn len(&self) -> usize {
        self.ordinals.len()
    }

    fn dim(&self) -> Option<usize> {
        self.dim
    }

    /// The whole slab, holes included and marked, once a vector has been stored.
    fn as_slab(&self) -> Option<VectorSlab<'_>> {
        let dim = self.dim?;
        Some(VectorSlab {
            data: self.slab.as_slice(),
            dim,
            ids: self.ids.as_slice(),
            live: self.live.as_slice(),
        })
    }
}
