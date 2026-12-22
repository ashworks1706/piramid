//! Search errors.

use piramid_hardware::compute::Metric;
use thiserror::Error;

/// A search could not be served.
#[derive(Error, Debug)]
pub enum SearchError {
    /// A search named a metric other than the one the collection was created with.
    #[error(
        "the collection is measured by {} and cannot be searched by {}",
        .collection.as_str(),
        .requested.as_str()
    )]
    MetricMismatch {
        /// The metric stored in the collection's manifest.
        collection: Metric,
        /// The metric the search asked for.
        requested: Metric,
    },

    /// A request named an inverted-file setting for a collection with an exact index.
    #[error("collection {collection} has an exact index; {setting} applies to an ivf index")]
    NotIvf {
        /// The collection the request named.
        collection: String,
        /// The setting the request named.
        setting: &'static str,
    },

    /// A search asked for a partition count outside 1 to the trained nlist.
    #[error("nprobe must be between 1 and nlist ({nlist}), got {nprobe}")]
    InvalidNprobe {
        /// The partitions the search asked for.
        nprobe: usize,
        /// The partitions the collection holds.
        nlist: usize,
    },

    /// Training asked for more partitions than there are live documents.
    #[error("training {nlist} partitions needs at least {nlist} live documents, found {live}")]
    TooFewToTrain {
        /// The partitions training was asked for.
        nlist: usize,
        /// The live documents in the collection.
        live: usize,
    },
}
