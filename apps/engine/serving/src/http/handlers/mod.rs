//! Endpoint handlers, one module per resource.

// very thin on purpose: take the request apart, call one service, wrap the answer. if there is an
// if in here that isnt about http, its in the wrong place.

pub mod collections;
pub mod config;
pub mod embeddings;
pub mod generation;
pub mod health;
pub mod metrics;
pub mod search;
pub mod vectors;
pub mod version;

pub use collections::*;
pub use config::*;
pub use embeddings::*;
pub use generation::*;
pub use health::*;
pub use metrics::*;
pub use search::*;
pub use vectors::*;
pub use version::*;
