//! Search settings.

use serde::{Deserialize, Serialize};

use piramid_hardware::compute::Metric;

/// The metric and index a new collection is created with, and how a batch of queries runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchConfig {
    /// Metric a collection is created with. A collection keeps the metric it was created with.
    pub metric: Metric,

    /// How a collection finds the candidates a query scores.
    pub index: IndexConfig,

    /// Fan a batch of queries across the worker threads.
    pub parallel: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        SearchConfig {
            metric: Metric::Cosine,
            index: IndexConfig::Exact {},
            parallel: true,
        }
    }
}

impl SearchConfig {
    /// Reject an index that cannot be trained or probed.
    pub fn validate(&self) -> Result<(), String> {
        match self.index {
            IndexConfig::Exact {} => Ok(()),
            IndexConfig::Ivf(ivf) => ivf
                .validate()
                .map_err(|error| format!("runtime.search.index: {error}")),
        }
    }
}

// exact = look at everything. always right, and with a few thousand vectors its fast anyway. ivf
// = look only at the nearest groups. faster with many vectors, but it can miss one.
/// How a collection finds the candidates a query scores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum IndexConfig {
    /// Every stored vector is scored against the query.
    Exact {},
    /// Vectors are grouped under their nearest centroid and a query scores the nearest groups.
    Ivf(IvfConfig),
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self::Exact {}
    }
}

/// Inverted-file index settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct IvfConfig {
    // why the square root? with 10000 vectors its 100 groups with about 100 in each. too few
    // groups and each one is huge, too many and we spend all the time comparing with centroids.
    // the root sits in the middle.
    /// Number of partitions. None trains the square root of the live document count, at least nprobe.
    pub nlist: Option<usize>,
    /// Partitions a query scores unless the request names its own.
    pub nprobe: usize,
    // groups made from 50 vectors are just random. so wait until there is enough to see a
    // pattern, and until then look at everything.
    /// Live documents at which the partitions are trained. Until then a query scores every vector.
    pub train_after: usize,
    /// Upper bound on k-means iterations when training.
    pub max_iterations: usize,
}

impl Default for IvfConfig {
    fn default() -> Self {
        Self {
            nlist: None,
            nprobe: 8,
            train_after: 10_000,
            max_iterations: 20,
        }
    }
}

impl IvfConfig {
    /// Reject settings that cannot be trained or probed.
    pub fn validate(&self) -> Result<(), String> {
        if self.nprobe == 0 {
            return Err("nprobe must be at least 1".into());
        }
        if self.max_iterations == 0 {
            return Err("max_iterations must be at least 1".into());
        }
        if self.train_after < self.nprobe {
            return Err(format!(
                "train_after ({}) must be at least nprobe ({})",
                self.train_after, self.nprobe
            ));
        }
        if let Some(nlist) = self.nlist {
            if nlist == 0 {
                return Err("nlist must be at least 1".into());
            }
            if self.train_after < nlist {
                return Err(format!(
                    "train_after ({}) must be at least nlist ({nlist}), one document per centroid",
                    self.train_after
                ));
            }
            if self.nprobe > nlist {
                return Err(format!(
                    "nprobe ({}) must not exceed nlist ({nlist})",
                    self.nprobe
                ));
            }
        }
        Ok(())
    }

    /// The partition count trained over live documents: nlist, or the square root of live and
    /// at least nprobe.
    pub fn nlist_for(&self, live: usize) -> usize {
        self.nlist
            .unwrap_or_else(|| ((live as f64).sqrt().round() as usize).max(self.nprobe))
    }
}
