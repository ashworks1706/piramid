//! Persistence primitives: records, WAL, sidecars, mmap, and vector layout.

// one collection = one big data file and a few small helpers next to it:
// docs.db -> the documents, one after another
// docs.db.offsets.db -> which document is where in that file
// docs.db.manifest.db -> name, metric, vector width, count
// docs.db.wal.db -> what we did since the last checkpoint
// docs.db.ivf.db -> the trained centroids, only with an ivf index
pub mod centroids;
pub mod codec;
pub mod manifest;
pub mod record_store;
pub mod sidecars;
pub mod vectors;
pub mod wal;

pub use centroids::Centroids;
pub use manifest::CollectionMetadata;
pub use sidecars::SidecarManager;
pub use vectors::{HashMapVectorReader, VectorReader, VectorSlab};
