//! Query execution: exact scoring, filtering and ranking.

pub mod engine;
mod top_k;

pub use engine::{search, search_batch, SearchParams, SearchTarget};
