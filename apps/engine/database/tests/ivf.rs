#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "assertions in tests"
)]
//! The inverted-file index: training, probing, upkeep on writes, persistence, and min_score.

use std::fs;

use piramid_core::config::{CollectionConfig, IndexConfig, IvfConfig};
use piramid_core::metadata::metadata;
use piramid_core::{Document, Hit};
use piramid_database::search::SearchParams;
use piramid_database::storage::SidecarManager;
use piramid_database::{Collection, CollectionOpenOptions};
use piramid_hardware::compute::Metric;
use uuid::Uuid;

const DIM: usize = 8;

fn fresh_path(name: &str) -> String {
    let dir = env!("CARGO_TARGET_TMPDIR");
    fs::create_dir_all(dir).unwrap();
    let path = format!("{dir}/ivf_{name}.db");
    let _ = fs::remove_file(&path);
    for sidecar in SidecarManager::at(&path).all_paths() {
        let _ = fs::remove_file(&sidecar);
        let _ = fs::remove_file(format!("{sidecar}.tmp"));
    }
    path
}

fn ivf(nlist: usize, nprobe: usize, train_after: usize) -> IvfConfig {
    IvfConfig {
        nlist: Some(nlist),
        nprobe,
        train_after,
        ..IvfConfig::default()
    }
}

fn config_with(index: IndexConfig) -> CollectionConfig {
    let mut config = CollectionConfig::default();
    config.search.index = index;
    config.search.metric = Metric::Euclidean;
    config
}

fn open(path: &str, index: IndexConfig) -> Collection {
    Collection::open_with_options(
        path,
        CollectionOpenOptions {
            config: config_with(index),
        },
    )
    .unwrap()
}

/// A deterministic generator of floats in -1 to 1.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

/// The centre of cluster c: a large value on axis c modulo DIM, signed by c / DIM.
fn centre(cluster: usize) -> [f32; DIM] {
    let mut centre = [0.0; DIM];
    let sign = if (cluster / DIM).is_multiple_of(2) {
        1.0
    } else {
        -1.0
    };
    centre[cluster % DIM] = 10.0 * sign;
    centre[(cluster + 3) % DIM] += 4.0 * (cluster / (2 * DIM)) as f32 + 1.0;
    centre
}

/// count documents around clusters centres, tagged with their cluster.
fn clustered(clusters: usize, count: usize, seed: u64) -> Vec<Document> {
    let mut rng = Lcg(seed);
    (0..count)
        .map(|i| {
            let cluster = i % clusters;
            let vector = centre(cluster).map(|value| value + rng.next() * 0.5);
            Document::with_metadata(
                vector.to_vec(),
                format!("doc {i}"),
                metadata([("cluster", (cluster as i64).into())]),
            )
        })
        .collect()
}

fn search(collection: &Collection, query: &[f32], k: usize, nprobe: Option<usize>) -> Vec<Hit> {
    collection
        .search(
            query,
            k,
            Metric::Euclidean,
            SearchParams {
                nprobe,
                ..SearchParams::default()
            },
        )
        .unwrap()
}

fn ids(hits: &[Hit]) -> Vec<Uuid> {
    hits.iter().map(|hit| hit.document.id).collect()
}

fn list_total(collection: &Collection) -> usize {
    collection.ivf_stats().unwrap().list_sizes.iter().sum()
}

#[test]
fn an_untrained_ivf_collection_scores_every_vector() {
    let exact_path = fresh_path("untrained_exact");
    let ivf_path = fresh_path("untrained_ivf");
    let mut exact = open(&exact_path, IndexConfig::default());
    let mut partitioned = open(&ivf_path, IndexConfig::Ivf(ivf(4, 1, 1000)));
    let documents = clustered(4, 50, 1);
    exact.insert_batch(documents.clone()).unwrap();
    partitioned.insert_batch(documents).unwrap();

    let stats = partitioned.ivf_stats().unwrap();
    assert_eq!(stats.nlist, None);
    assert_eq!(stats.list_sizes, vec![50]);
    let query = centre(2);
    assert_eq!(
        ids(&search(&partitioned, &query, 50, None)),
        ids(&search(&exact, &query, 50, None))
    );
}

#[test]
fn partitions_train_when_the_live_count_reaches_train_after() {
    let path = fresh_path("train_after");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(4, 1, 64)));
    let mut documents = clustered(4, 64, 2);
    let last = documents.pop().unwrap();
    collection.insert_batch(documents).unwrap();
    assert_eq!(collection.ivf_stats().unwrap().nlist, None);
    assert!(!fs::exists(SidecarManager::at(&path).ivf_path()).unwrap());

    collection.insert(last).unwrap();

    let stats = collection.ivf_stats().unwrap();
    assert_eq!(stats.nlist, Some(4));
    assert_eq!(stats.list_sizes.len(), 4);
    assert_eq!(list_total(&collection), 64);
    assert!(fs::exists(SidecarManager::at(&path).ivf_path()).unwrap());
}

#[test]
fn probing_every_partition_matches_the_exact_scan() {
    let exact_path = fresh_path("all_probes_exact");
    let ivf_path = fresh_path("all_probes_ivf");
    let mut exact = open(&exact_path, IndexConfig::default());
    let mut partitioned = open(&ivf_path, IndexConfig::Ivf(ivf(8, 1, 200)));
    let documents = clustered(8, 400, 3);
    exact.insert_batch(documents.clone()).unwrap();
    partitioned.insert_batch(documents).unwrap();
    assert_eq!(partitioned.ivf_stats().unwrap().nlist, Some(8));

    let mut rng = Lcg(99);
    for _ in 0..10 {
        let query: Vec<f32> = (0..DIM).map(|_| rng.next() * 10.0).collect();
        let all = search(&partitioned, &query, 10, Some(8));
        let truth = search(&exact, &query, 10, None);
        assert_eq!(ids(&all), ids(&truth));
    }
}

#[test]
fn a_query_scores_only_the_partitions_nearest_it() {
    let path = fresh_path("nearest_partition");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(4, 1, 200)));
    collection.insert_batch(clustered(4, 200, 4)).unwrap();

    let hits = search(&collection, &centre(2), 60, None);

    assert_eq!(hits.len(), 50, "one partition of 50 rows is scored");
    for hit in &hits {
        assert_eq!(hit.document.metadata.get("cluster"), Some(&2i64.into()));
    }
}

#[test]
fn clustered_data_keeps_high_recall_at_a_small_nprobe() {
    let exact_path = fresh_path("recall_exact");
    let ivf_path = fresh_path("recall_ivf");
    let mut exact = open(&exact_path, IndexConfig::default());
    let mut partitioned = open(&ivf_path, IndexConfig::Ivf(ivf(32, 4, 2000)));
    let documents = clustered(32, 2000, 5);
    exact.insert_batch(documents.clone()).unwrap();
    partitioned.insert_batch(documents).unwrap();

    let mut rng = Lcg(7);
    let mut found = 0;
    let queries = 50;
    for q in 0..queries {
        let query = centre(q % 32).map(|value| value + rng.next());
        let truth = ids(&search(&exact, &query, 10, None));
        let approximate = ids(&search(&partitioned, &query, 10, None));
        found += approximate.iter().filter(|id| truth.contains(id)).count();
    }
    let recall = found as f32 / (queries * 10) as f32;
    assert!(recall >= 0.95, "recall@10 {recall}");
}

#[test]
fn a_filtered_ivf_search_returns_only_matching_documents() {
    let path = fresh_path("filtered");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(4, 4, 200)));
    collection.insert_batch(clustered(4, 200, 6)).unwrap();
    let filter = piramid_core::metadata::Filter::new().eq("cluster", 1i64);

    let hits = collection
        .search(
            &centre(3),
            5,
            Metric::Euclidean,
            SearchParams {
                filter: Some(&filter),
                ..SearchParams::default()
            },
        )
        .unwrap();

    assert_eq!(hits.len(), 5);
    for hit in &hits {
        assert_eq!(hit.document.metadata.get("cluster"), Some(&1i64.into()));
    }
}

#[test]
fn deleted_and_moved_documents_leave_their_partition() {
    let path = fresh_path("upkeep");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(4, 1, 100)));
    let documents = clustered(4, 100, 8);
    let gone = documents[0].id;
    let moved = documents[1].id;
    collection.insert_batch(documents).unwrap();

    collection.delete(&gone).unwrap();
    assert_eq!(list_total(&collection), 99);
    assert!(!ids(&search(&collection, &centre(0), 100, Some(4))).contains(&gone));

    collection
        .update_vector(&moved, centre(3).to_vec())
        .unwrap();
    assert_eq!(list_total(&collection), 99);
    let near_three = ids(&search(&collection, &centre(3), 1, None));
    assert_eq!(near_three, vec![moved]);
}

#[test]
fn centroids_survive_a_reopen_without_retraining() {
    let path = fresh_path("reopen");
    let index = IndexConfig::Ivf(ivf(8, 2, 300));
    let query = centre(5).map(|value| value + 0.3);
    let (stats, before) = {
        let mut collection = open(&path, index);
        collection.insert_batch(clustered(8, 300, 9)).unwrap();
        collection.checkpoint().unwrap();
        (
            collection.ivf_stats().unwrap(),
            ids(&search(&collection, &query, 10, None)),
        )
    };
    let sidecar = fs::read(SidecarManager::at(&path).ivf_path()).unwrap();

    let reopened = open(&path, index);

    assert_eq!(reopened.ivf_stats().unwrap(), stats);
    assert_eq!(ids(&search(&reopened, &query, 10, None)), before);
    assert_eq!(
        fs::read(SidecarManager::at(&path).ivf_path()).unwrap(),
        sidecar
    );
}

#[test]
fn an_exact_collection_reopened_as_ivf_trains_at_open() {
    let path = fresh_path("exact_then_ivf");
    {
        let mut collection = open(&path, IndexConfig::default());
        collection.insert_batch(clustered(4, 64, 10)).unwrap();
        collection.checkpoint().unwrap();
        assert_eq!(collection.ivf_stats(), None);
    }

    let reopened = open(&path, IndexConfig::Ivf(ivf(4, 1, 64)));

    assert_eq!(reopened.ivf_stats().unwrap().nlist, Some(4));
    assert_eq!(list_total(&reopened), 64);
}

#[test]
fn training_again_replaces_the_centroids() {
    let path = fresh_path("retrain");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(4, 1, 1000)));
    collection.insert_batch(clustered(4, 100, 11)).unwrap();
    assert_eq!(collection.ivf_stats().unwrap().nlist, None);

    let stats = collection.train_ivf().unwrap();

    assert_eq!(stats.nlist, Some(4));
    assert_eq!(stats.list_sizes.iter().sum::<usize>(), 100);
    assert_eq!(collection.ivf_stats().unwrap(), stats);
    assert!(fs::exists(SidecarManager::at(&path).ivf_path()).unwrap());
}

#[test]
fn an_exact_collection_refuses_nprobe_and_training() {
    let path = fresh_path("exact_refuses");
    let mut collection = open(&path, IndexConfig::default());
    collection.insert_batch(clustered(2, 10, 12)).unwrap();

    let error = collection
        .search(
            &centre(0),
            1,
            Metric::Euclidean,
            SearchParams {
                nprobe: Some(2),
                ..SearchParams::default()
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("exact index"), "{error}");
    let error = collection.train_ivf().unwrap_err();
    assert!(error.to_string().contains("exact index"), "{error}");
}

#[test]
fn nprobe_outside_one_to_nlist_is_refused() {
    let path = fresh_path("nprobe_range");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(4, 1, 40)));
    collection.insert_batch(clustered(4, 40, 13)).unwrap();

    for nprobe in [0, 5] {
        let error = collection
            .search(
                &centre(0),
                1,
                Metric::Euclidean,
                SearchParams {
                    nprobe: Some(nprobe),
                    ..SearchParams::default()
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("nprobe"), "{error}");
    }
}

#[test]
fn training_needs_a_document_per_partition() {
    let path = fresh_path("too_few");
    let mut collection = open(&path, IndexConfig::Ivf(ivf(16, 1, 1000)));
    collection.insert_batch(clustered(2, 5, 14)).unwrap();

    let error = collection.train_ivf().unwrap_err();

    assert!(error.to_string().contains("at least 16"), "{error}");
    assert_eq!(collection.ivf_stats().unwrap().nlist, None);
}

#[test]
fn changing_the_index_needs_a_reopen() {
    let path = fresh_path("reopen_setting");
    let collection = open(&path, IndexConfig::default());

    assert_eq!(
        collection.setting_needing_reopen(&config_with(IndexConfig::Ivf(ivf(4, 1, 100)))),
        Some("runtime.search.index")
    );
}

#[test]
fn min_score_keeps_only_hits_at_or_above_it() {
    for index in [IndexConfig::default(), IndexConfig::Ivf(ivf(4, 4, 100))] {
        let path = fresh_path(&format!(
            "min_score_{}",
            matches!(index, IndexConfig::Ivf(_))
        ));
        let mut collection = open(&path, index);
        collection.insert_batch(clustered(4, 100, 15)).unwrap();
        let query = centre(1);
        let all = search(&collection, &query, 100, None);
        let cutoff = all[9].score;

        let kept = collection
            .search(
                &query,
                100,
                Metric::Euclidean,
                SearchParams {
                    min_score: Some(cutoff),
                    ..SearchParams::default()
                },
            )
            .unwrap();

        assert!(kept.len() >= 10, "{}", kept.len());
        assert!(kept.iter().all(|hit| hit.score >= cutoff));
        assert_eq!(ids(&kept), ids(&all[..kept.len()]));
        let capped = collection
            .search(
                &query,
                3,
                Metric::Euclidean,
                SearchParams {
                    min_score: Some(cutoff),
                    ..SearchParams::default()
                },
            )
            .unwrap();
        assert_eq!(ids(&capped), ids(&all[..3]));
    }
}
