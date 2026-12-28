//! Document insert, read and delete operations.

mod read;
mod write;

pub use read::{get_vector, list_vectors};
pub use write::{delete_vector, delete_vectors, insert_vector, upsert_vector};
