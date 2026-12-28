//! Use cases behind the HTTP handlers, and the API shapes they take and return.

// what the server can do, without any http in it. a handler unpacks the request, calls one
// function in here and packs the answer.
//
// the same names are in three places: http/handlers/search.rs calls services/search.rs, and the
// json shapes are in services/api/search.rs. so if you know one, you know where the others are.

pub mod api;
pub mod collections;
pub mod config;
pub mod convert;
pub mod embeddings;
pub mod generation;
pub mod health;
pub mod metrics;
pub mod search;
pub mod vectors;

mod duration;
mod wal;

/// Error message for a document id that is not in the collection.
pub const VECTOR_NOT_FOUND: &str = "Vector not found";
/// Error message for an embedding request when no provider is configured.
pub const EMBEDDING_NOT_CONFIGURED: &str = "Embedding service not configured";

// one batch holds the lock the whole time. so there has to be some limit, or one big import blocks
// everybody.
/// Most vectors one request may insert, delete or search with.
const MAX_BATCH_SIZE: usize = 10_000;
