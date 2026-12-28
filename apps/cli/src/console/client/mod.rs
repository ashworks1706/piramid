//! The HTTP client of the console, and what it reads from a running server.

// the console talks to the server over http like everybody else, no secret door. so it can also
// watch a server on another machine.

mod error;
mod http;
mod responses;

pub use error::ClientError;
pub use http::{parse, render_config, root_cause, summarize, Client};
pub use responses::{
    CollectionHealth, CollectionInfo, CollectionList, CollectionMetrics, Compacted, GpuBudget,
    GpuMetrics, GpuPool, HostMetrics, InferenceMetrics, Metrics, Readyz, Snapshot, Version,
    WalStats,
};
