//! The collections in the data directory, read from their manifests and file sizes.

use std::fs;
use std::io::ErrorKind;

use super::report::{value_or, Report};
use crate::error::{PiramidError, StorageError};
use crate::storage::SidecarManager;

const HOW_COUNTED: &str = "\
Each collection is read from its manifest and file sizes, without opening it. Document
counts are as of the last checkpoint; writes still in the write-ahead log are not counted.";

const CHECKPOINT_TIME: &str = "\
The time of the last checkpoint is kept in memory. A running server reports it at
GET /api/metrics.";

pub(super) fn add_collections(report: &mut Report, data_dir: &str) {
    report.section("Collections", 14);
    let collection_names = match crate::collection_names(data_dir) {
        Ok(collection_names) => collection_names,
        Err(error) => {
            report.line(format!("failed to list {data_dir}: {error}"));
            report.blank();
            return;
        }
    };
    report.field("collections", collection_names.len());
    report.blank();
    report.line(HOW_COUNTED);
    report.blank();
    for collection_name in &collection_names {
        add_collection(report, data_dir, collection_name);
    }
    report.line(CHECKPOINT_TIME);
    report.blank();
}

fn add_collection(report: &mut Report, data_dir: &str, collection_name: &str) {
    let record_path = crate::record_path(data_dir, collection_name);
    let sidecars = SidecarManager::at(&record_path);
    report.subsection(collection_name, 16);
    add_manifest(report, &sidecars);
    report.field("record_bytes", file_size(&record_path));
    report.field("wal_bytes", file_size(&sidecars.wal_path()));
    report.field("offsets_bytes", file_size(&sidecars.offsets_path()));
    report.blank();
}

fn add_manifest(report: &mut Report, sidecars: &SidecarManager) {
    match sidecars.load_manifest() {
        Ok(Some(manifest)) => {
            report.field("documents", manifest.vector_count);
            report.field(
                "dimension",
                value_or(manifest.dimensions, "none, no vector stored"),
            );
            report.field("metric", manifest.metric.as_str());
            report.field("schema_version", manifest.schema_version);
        }
        Ok(None) => report.field("manifest", "missing"),
        // an old version is not a broken file, so say it by name. then you know what to do.
        Err(PiramidError::Storage(StorageError::LegacyManifest { .. })) => {
            report.field(
                "schema_version",
                "1, written by Piramid 0.2, must be re-ingested",
            );
        }
        Err(error) => report.field("manifest", format!("unreadable: {error}")),
    }
}

/// The byte size of the file at path, or why it has none.
fn file_size(path: &str) -> String {
    match fs::metadata(path) {
        Ok(metadata) => metadata.len().to_string(),
        Err(error) if error.kind() == ErrorKind::NotFound => "none".to_owned(),
        Err(error) => format!("unreadable: {error}"),
    }
}
