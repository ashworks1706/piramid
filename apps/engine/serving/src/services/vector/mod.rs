//! Document insert, read, delete and search operations.

mod read;
mod search;
mod write;

pub use read::{get_vector, list_vectors};
pub use search::{range_search_vectors, search_vectors};
pub use write::{delete_vector, delete_vectors, insert_vector, upsert_vector};

// one batch holds the write lock the whole time. so there has to be some limit, or one big import
// blocks everybody.
pub(super) const MAX_BATCH_SIZE: usize = 10_000;
