//! The collection object and the operations it exposes.

use std::collections::HashMap;

use piramid_core::clock::unix_secs;
use piramid_core::config::{CollectionConfig, IndexConfig};
use piramid_core::error::{ConfigError, Result, SearchError, StorageError};
use piramid_core::metadata::Metadata;
use piramid_core::{Document, Hit};
use piramid_hardware::compute::strategies::for_mode;
use piramid_hardware::compute::Metric;
use uuid::Uuid;

use super::checkpoint::CheckpointManager;
use super::{checkpoint, open, search_target};
use crate::resident::{IvfStats, Partitions, ResidentManager};
use crate::search::SearchParams;
use crate::storage::manifest::CollectionMetadata;
use crate::storage::record_store::RecordStore;
use crate::storage::sidecars::{warm_file, EntryPointer};
use crate::storage::vectors::VectorReader;
use crate::storage::wal::WalEntry;
use crate::storage::SidecarManager;
use crate::{document, CollectionOpenOptions};

/// One open collection: its data file, offsets, resident vectors and metadata, manifest and log.
pub struct Collection {
    pub(crate) record_store: RecordStore,
    pub(crate) offsets: HashMap<Uuid, EntryPointer>,
    pub(crate) resident: ResidentManager,
    /// Config the collection runs with; search.metric is not the metric it scores with.
    pub config: CollectionConfig,
    /// Name, metric, width, counts and timestamps.
    pub manifest: CollectionMetadata,
    /// Path of the data file; sidecar paths derive from it.
    pub path: String,
    /// Write-ahead log and checkpoint counters.
    pub checkpoint: CheckpointManager,
    // the files on the disk and what we have in memory might not match anymore. reading an old
    // value is annoying, but writing now could break it for good. so stop writing, and opening it
    // again repairs it.
    /// Why a committed compaction could not finish in memory; while set, writes are refused.
    pub(crate) unfinished_compaction: Option<String>,
}

// what everybody can do with a collection.
impl Collection {
    /// Open or create the collection at path with default configuration.
    pub fn open(path: &str) -> Result<Self> {
        open::open(path, CollectionOpenOptions::default())
    }

    /// Open or create the collection at path with the given options.
    pub fn open_with_options(path: &str, options: CollectionOpenOptions) -> Result<Self> {
        open::open(path, options)
    }

    /// The document with id, or None when absent.
    pub fn get(&self, id: &Uuid) -> Result<Option<Document>> {
        document::get(self, id)
    }

    /// Up to limit documents in id order, skipping offset; errors on an offset with no document.
    pub fn page(&self, offset: usize, limit: usize) -> Result<Vec<Document>> {
        let mut ids: Vec<&Uuid> = self.offsets.keys().collect();
        ids.sort_unstable();
        ids.into_iter()
            .skip(offset)
            .take(limit)
            .map(|id| {
                document::get(self, id)?.ok_or_else(|| {
                    StorageError::CorruptedSidecar(format!(
                        "the offsets name document {id}, which the record store does not hold"
                    ))
                    .into()
                })
            })
            .collect()
    }

    /// Every document in id order. Errors like [Collection::page].
    pub fn get_all(&self) -> Result<Vec<Document>> {
        self.page(0, usize::MAX)
    }

    /// Log and store a new document and return its id.
    pub fn insert(&mut self, document: Document) -> Result<Uuid> {
        document::insert(self, document)
    }

    /// Log and store new documents and return their ids.
    pub fn insert_batch(&mut self, documents: Vec<Document>) -> Result<Vec<Uuid>> {
        document::insert_batch(self, documents)
    }

    /// Replace the document with the same id, or insert it when absent, and return its id.
    pub fn upsert(&mut self, document: Document) -> Result<Uuid> {
        document::upsert(self, document)
    }

    /// Replace the metadata of the document with id. False when it was absent.
    pub fn update_metadata(&mut self, id: &Uuid, metadata: Metadata) -> Result<bool> {
        document::update_metadata(self, id, metadata)
    }

    /// Replace the vector of the document with id. False when it was absent.
    pub fn update_vector(&mut self, id: &Uuid, vector: Vec<f32>) -> Result<bool> {
        document::update_vector(self, id, vector)
    }

    /// Remove the document with id. False when it was absent.
    pub fn delete(&mut self, id: &Uuid) -> Result<bool> {
        document::delete(self, id)
    }

    /// Remove the documents with the given ids and return how many were present.
    pub fn delete_batch(&mut self, ids: &[Uuid]) -> Result<usize> {
        document::delete_batch(self, ids)
    }

    /// The k best hits for query matching the filter in params; errors if metric is wrong for it.
    pub fn search(
        &self,
        query: &[f32],
        k: usize,
        metric: Metric,
        params: SearchParams<'_>,
    ) -> Result<Vec<Hit>> {
        search_target::search(self, query, k, metric, params)
    }

    /// The k best hits for each query, one list per query. Errors like [Collection::search].
    pub fn search_batch(
        &self,
        queries: &[Vec<f32>],
        k: usize,
        metric: Metric,
        params: SearchParams<'_>,
    ) -> Result<Vec<Vec<Hit>>> {
        search_target::search_batch(self, queries, k, metric, params)
    }

    /// Save the sidecars, then mark and rotate the write-ahead log.
    pub fn checkpoint(&mut self) -> Result<()> {
        checkpoint::checkpoint(self)
    }

    /// Drain buffered log entries to the kernel.
    pub fn flush(&mut self) -> Result<()> {
        checkpoint::flush(self)
    }

    /// Faults the data file, the offsets and the WAL into the page cache.
    pub fn warm_page_cache(&self) {
        self.record_store.warm_page_cache();
        let sidecars = SidecarManager::at(&self.path);
        for path in [sidecars.offsets_path(), sidecars.wal_path()] {
            if let Err(error) = warm_file(&path) {
                tracing::warn!(
                    target: "piramid::collections",
                    %path,
                    %error,
                    "could not warm page cache for file"
                );
            }
        }
    }

    /// Name, metric, width, counts and timestamps.
    pub fn manifest(&self) -> &CollectionMetadata {
        &self.manifest
    }

    /// Configuration the collection runs with.
    pub fn config(&self) -> &CollectionConfig {
        &self.config
    }

    /// The metric the collection was created with, which every search of it scores with.
    pub fn metric(&self) -> Metric {
        self.manifest.metric
    }

    /// Number of live documents.
    pub fn count(&self) -> usize {
        self.offsets.len()
    }

    /// Approximate resident size: mmap plus offsets plus resident vectors and metadata.
    pub fn memory_usage_bytes(&self) -> Result<usize> {
        let offsets_bytes = self.offsets.capacity() * std::mem::size_of::<(Uuid, EntryPointer)>();

        Ok(self.record_store.mapped_len()? + offsets_bytes + self.resident.memory_usage_bytes())
    }

    /// The resident vectors of every live document.
    pub fn vector_reader(&self) -> &dyn VectorReader {
        &self.resident
    }

    /// The resident metadata of every live document, keyed by id.
    pub fn metadata_view(&self) -> &HashMap<Uuid, Metadata> {
        self.resident.metadata()
    }

    // some settings we can just change while running, like the limits. others are baked in when
    // the collection opens, like mmap or the index. saying "ok" and doing nothing would be the
    // worst answer, so name the setting and refuse.
    /// First setting in next that needs a reopen, named by its path; None if next applies live.
    pub fn setting_needing_reopen(&self, next: &CollectionConfig) -> Option<&'static str> {
        let current = &self.config;
        [
            (
                current.quantization != next.quantization,
                "runtime.quantization",
            ),
            (
                current.search.index != next.search.index,
                "runtime.search.index",
            ),
            (current.memory != next.memory, "runtime.memory"),
            (current.hardware != next.hardware, "startup.hardware"),
            (
                current.wal.enabled != next.wal.enabled,
                "runtime.wal.enabled",
            ),
            (
                current.wal.sync_on_write != next.wal.sync_on_write,
                "runtime.wal.sync_on_write",
            ),
        ]
        .into_iter()
        .find_map(|(differs, name)| differs.then_some(name))
    }

    /// Applies live settings (parallel, limits, WAL, execution); errors if next needs a reopen.
    pub fn apply_live_settings(&mut self, next: &CollectionConfig) -> Result<()> {
        if let Some(setting) = self.setting_needing_reopen(next) {
            return Err(ConfigError::Invalid(format!(
                "{setting} changed; it applies when the collection is opened"
            ))
            .into());
        }
        if let Some(partitions) = self.resident.partitions_mut() {
            partitions.set_kernels(for_mode(next.execution)?);
        }
        self.config.search.parallel = next.search.parallel;
        self.config.limits = next.limits;
        self.config.wal = next.wal;
        self.config.execution = next.execution;
        Ok(())
    }

    /// Counts and sizes of the ivf partitions. None for a collection with an exact index.
    pub fn ivf_stats(&self) -> Option<IvfStats> {
        self.resident.partitions().map(Partitions::stats)
    }

    /// Train the ivf partitions over every live document now, replacing any earlier centroids, and
    /// persist the centroids to the ivf sidecar.
    pub fn train_ivf(&mut self) -> Result<IvfStats> {
        if self.resident.partitions().is_none() {
            return Err(SearchError::NotIvf {
                collection: self.manifest.name.clone(),
                setting: "training",
            }
            .into());
        }
        let started = std::time::Instant::now();
        self.resident.train_ivf()?;
        let partitions = self.resident.partitions().ok_or_else(|| {
            StorageError::CorruptedData("the ivf partitions vanished while training".into())
        })?;
        if let Some(centroids) = partitions.centroids() {
            SidecarManager::at(&self.path).save_centroids(centroids)?;
        }
        let stats = partitions.stats();
        tracing::info!(
            target: "piramid::writes",
            collection = %self.manifest.name,
            nlist = stats.nlist,
            live = self.offsets.len(),
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            "trained ivf partitions"
        );
        Ok(stats)
    }
}

// the parts the other files of this crate need to do it.
impl Collection {
    /// Refuse a write while a committed compaction is unfinished in memory.
    pub(crate) fn ensure_writable(&self) -> Result<()> {
        match &self.unfinished_compaction {
            None => Ok(()),
            Some(reason) => Err(StorageError::CompactionUnfinished {
                collection: self.manifest.name.clone(),
                reason: reason.clone(),
            }
            .into()),
        }
    }

    /// Write an operation to the log before it is done.
    pub(crate) fn log(&mut self, mut entry: WalEntry) -> Result<()> {
        self.checkpoint.wal.log(&mut entry)
    }

    /// Count a finished write, and checkpoint when one is due.
    pub(crate) fn track_operation(&mut self) -> Result<()> {
        let now = unix_secs()?;
        if self.checkpoint.should_checkpoint(&self.config.wal, now)? {
            checkpoint::checkpoint(self)?;
            self.checkpoint.reset_counter();
        }
        Ok(())
    }

    /// Train the ivf partitions once the live count reaches train_after.
    pub(crate) fn train_ivf_if_due(&mut self) -> Result<()> {
        if self.resident.ivf_due() {
            self.train_ivf()?;
        }
        Ok(())
    }

    // memory is only a copy. the file is the truth, so we can always build this again from zero.
    /// Replace the resident vectors and metadata with those of every document the offsets name,
    /// then train the partitions when they are due.
    pub(crate) fn load_resident(&mut self) -> Result<()> {
        let mut resident = self.empty_resident()?;
        for (id, pointer) in &self.offsets {
            let document = self.record_store.read_document(pointer)?;
            resident.put_vector(*id, document.vector())?;
            resident.put_metadata(*id, document.metadata);
        }
        self.resident = resident;
        self.train_ivf_if_due()
    }

    /// Empty resident state for the configured index. An ivf index takes the centroids of the ivf
    /// sidecar when they were trained under the metric, width and nlist of this collection.
    fn empty_resident(&self) -> Result<ResidentManager> {
        let IndexConfig::Ivf(ivf) = self.config.search.index else {
            return Ok(ResidentManager::new());
        };
        let metric = self.metric();
        let centroids = SidecarManager::at(&self.path)
            .load_centroids()?
            // old centroids are only good if nothing changed since then. otherwise forget them
            // and train again, its just time.
            .filter(|centroids| {
                centroids.metric == metric
                    && Some(centroids.dim) == self.manifest.dimensions
                    && centroids.nlist() >= ivf.nprobe
                    && ivf.nlist.is_none_or(|nlist| nlist == centroids.nlist())
            });
        Ok(ResidentManager::with_partitions(Partitions::new(
            ivf,
            metric,
            for_mode(self.config.execution)?,
            centroids,
        )))
    }
}
