//! The resident state of one collection, behind one entry point: [ResidentManager].

mod kmeans;
mod manager;
mod metadata_store;
mod partitions;
mod vector_store;

pub use manager::ResidentManager;
pub use metadata_store::MetadataStore;
pub use partitions::{IvfStats, Partitions};
pub use vector_store::{ordinal_for_row, VectorStore};
