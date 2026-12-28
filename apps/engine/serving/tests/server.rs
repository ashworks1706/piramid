#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "assertions in tests"
)]
//! Starts the real server on a loopback port and checks auth, rate limit and shutdown over TCP.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use piramid_core::config::{ApiKey, AuthConfig, Config, IndexConfig, IvfConfig, RateLimitConfig};
use piramid_hardware::compute::Metric;
use piramid_model::embeddings::EmbeddingsManager;
use piramid_serving::http::auth::{bearer_token, key_matches};
use piramid_serving::http::rate_limit::RateLimit;
use piramid_serving::http::serve::{ensure_not_exposed, serve, shutdown_outcome, ServeError};
use piramid_serving::state::AppState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const KEY: &str = "a-test-key-that-is-long-enough";

/// A server running on its own task, stopped by sending on shutdown.
struct Running {
    addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<Result<(), ServeError>>,
}

impl Running {
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    async fn stop(mut self) -> Result<(), ServeError> {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.task.await.unwrap()
    }
}

fn data_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("serve_{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn config(dir: &Path) -> Config {
    let mut config = Config::default();
    config.startup.data_dir = dir.to_string_lossy().into_owned();
    config
}

async fn start_on(bind: &str, config: Config) -> Running {
    let state = Arc::new(AppState::new(config, EmbeddingsManager::disabled()).unwrap());
    let listener = TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(serve(state, listener, async move {
        let _ = rx.await;
    }));
    Running {
        addr,
        shutdown: Some(tx),
        task,
    }
}

async fn start(config: Config) -> Running {
    start_on("127.0.0.1:0", config).await
}

#[tokio::test]
async fn health_is_open_and_every_other_route_needs_the_key() {
    let dir = data_dir("auth");
    let mut config = config(&dir);
    config.startup.http.auth.api_key = Some(ApiKey::new(KEY.to_string()).unwrap());
    let server = start(config).await;
    let http = reqwest::Client::new();

    for open in ["/api/health", "/api/readyz"] {
        let response = http.get(server.url(open)).send().await.unwrap();
        assert_eq!(response.status(), 200, "{open}");
    }

    for protected in [
        "/api/collections",
        "/api/metrics",
        "/metrics",
        "/api/config",
    ] {
        let missing = http.get(server.url(protected)).send().await.unwrap();
        assert_eq!(missing.status(), 401, "{protected} without a key");
        assert_eq!(
            missing.headers().get("www-authenticate").unwrap(),
            "Bearer",
            "{protected}"
        );

        let wrong = http
            .get(server.url(protected))
            .bearer_auth("not-the-key")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 401, "{protected} with the wrong key");

        let right = http
            .get(server.url(protected))
            .bearer_auth(KEY)
            .send()
            .await
            .unwrap();
        assert_eq!(right.status(), 200, "{protected} with the key");
    }

    let not_bearer = http
        .get(server.url("/api/collections"))
        .header("authorization", format!("Basic {KEY}"))
        .send()
        .await
        .unwrap();
    assert_eq!(not_bearer.status(), 401);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn readyz_reports_no_integrity_verdict_it_did_not_check() {
    let dir = data_dir("readyz");
    let server = start(config(&dir)).await;
    let http = reqwest::Client::new();

    let inserted = http
        .post(server.url("/api/collections/docs/vectors"))
        .json(&serde_json::json!({"vectors": [[1.0, 0.0, 0.0]], "texts": ["first"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(inserted.status(), 200);

    let body: serde_json::Value = http
        .get(server.url("/api/readyz"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(body.get("ok").is_none(), "{body}");
    let docs = &body["collections"][0];
    assert_eq!(docs["name"], "docs");
    assert_eq!(docs["loaded"], true);
    assert!(docs.get("integrity_ok").is_none(), "{docs}");
    assert!(docs.get("error").is_none(), "{docs}");

    server.stop().await.unwrap();
}

#[tokio::test]
async fn a_loopback_server_with_no_key_serves_without_authentication() {
    let dir = data_dir("loopback_open");
    let server = start(config(&dir)).await;

    let response = reqwest::get(server.url("/api/collections")).await.unwrap();
    assert_eq!(response.status(), 200);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn an_exposed_address_with_no_key_refuses_to_start() {
    let dir = data_dir("exposed");
    let server = start_on("0.0.0.0:0", config(&dir)).await;

    let error = server.task.await.unwrap().unwrap_err();
    let message = error.to_string();
    assert!(message.contains("PIRAMID_API_KEY"), "{message}");
    assert!(message.contains("allow_unauthenticated"), "{message}");
}

#[tokio::test]
async fn an_exposed_address_serves_when_authentication_is_explicitly_off() {
    let dir = data_dir("exposed_opt_out");
    let mut config = config(&dir);
    config.startup.http.auth.allow_unauthenticated = true;
    let server = start_on("0.0.0.0:0", config).await;
    let url = format!("http://127.0.0.1:{}/api/collections", server.addr.port());

    let response = reqwest::get(url).await.unwrap();
    assert_eq!(response.status(), 200);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn a_client_over_its_rate_gets_429_with_retry_after() {
    let dir = data_dir("rate_limit");
    let mut config = config(&dir);
    config.startup.http.rate_limit = Some(RateLimitConfig {
        requests_per_second: 1,
        burst: 2,
    });
    let server = start(config).await;
    let http = reqwest::Client::new();

    for _ in 0..2 {
        let response = http.get(server.url("/api/health")).send().await.unwrap();
        assert_eq!(response.status(), 200);
    }
    let limited = http.get(server.url("/api/health")).send().await.unwrap();
    assert_eq!(limited.status(), 429);
    let retry_after: u64 = limited
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(retry_after >= 1, "retry-after {retry_after}");
    let body: serde_json::Value = limited.json().await.unwrap();
    assert_eq!(body["code"], 429);

    server.stop().await.unwrap();
}

fn find_file(dir: &Path, suffix: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, suffix) {
                return Some(found);
            }
        } else if path.to_string_lossy().ends_with(suffix) {
            return Some(path);
        }
    }
    None
}

#[tokio::test]
async fn shutdown_finishes_an_in_flight_request_and_checkpoints_the_collection() {
    let dir = data_dir("shutdown");
    let server = start(config(&dir)).await;
    let http = reqwest::Client::new();

    let first = http
        .post(server.url("/api/collections/docs/vectors"))
        .json(&serde_json::json!({"vectors": [[1.0, 0.0, 0.0]], "texts": ["first"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 200);
    assert!(find_file(&dir, ".wal.meta").is_none());

    // Sends the headers and half the body, leaving the request in flight when shutdown starts.
    let body = serde_json::json!({"vectors": [[0.0, 1.0, 0.0]], "texts": ["second"]}).to_string();
    let (head, tail) = body.split_at(body.len() / 2);
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    let request = format!(
        "POST /api/collections/docs/vectors HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{head}",
        server.addr,
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let Running { shutdown, task, .. } = server;
    shutdown.unwrap().send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !task.is_finished(),
        "the server stopped with a request in flight"
    );
    assert!(
        TcpStream::connect(format!("127.0.0.1:{}", stream.peer_addr().unwrap().port()))
            .await
            .is_err(),
        "the server accepted a connection after shutdown began"
    );

    stream.write_all(tail.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");

    task.await.unwrap().unwrap();
    assert!(find_file(&dir, ".wal.meta").is_some());

    let reopened = AppState::new(config(&dir), EmbeddingsManager::disabled()).unwrap();
    let collection = reopened.get_existing_collection("docs").unwrap();
    assert_eq!(collection.read().count(), 2);
}

/// A server booted from a configuration file, with the state it serves.
async fn start_from_file(file: &Path) -> (Running, Arc<AppState>) {
    use piramid_core::config::loader::{load_from, ConfigSource};

    let source = ConfigSource {
        file: Some(file.to_path_buf()),
        ..ConfigSource::default()
    };
    let config = load_from(&source).unwrap();
    let state = Arc::new(
        AppState::new(config, EmbeddingsManager::disabled())
            .unwrap()
            .with_config_source(source),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(serve(state.clone(), listener, async move {
        let _ = rx.await;
    }));
    (
        Running {
            addr,
            shutdown: Some(tx),
            task,
        },
        state,
    )
}

// A refused reload leaves the configuration and open collections as they were.
#[tokio::test]
async fn a_reload_reaches_open_collections_and_refuses_what_needs_a_reopen() {
    let dir = data_dir("reload");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.yaml");
    let write_config = |runtime: &str| {
        std::fs::write(
            &file,
            format!(
                "startup:\n  data_dir: {}\nruntime:\n{runtime}",
                dir.join("data").display()
            ),
        )
        .unwrap();
    };
    write_config("  search:\n    parallel: false\n");
    let (server, state) = start_from_file(&file).await;
    let http = reqwest::Client::new();

    let inserted = http
        .post(server.url("/api/collections/docs/vectors"))
        .json(&serde_json::json!({"vectors": [[1.0, 0.0, 0.0]], "texts": ["first"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(inserted.status(), 200);
    let search = |state: &AppState| {
        state
            .collection_manager
            .get_existing("docs")
            .unwrap()
            .read()
            .config()
            .search
    };
    assert!(!search(&state).parallel);
    assert_eq!(search(&state).metric, Metric::Cosine);

    write_config("  search:\n    parallel: true\n    metric: dot\n");
    let reloaded = http
        .post(server.url("/api/config/reload"))
        .send()
        .await
        .unwrap();
    assert_eq!(reloaded.status(), 200, "{}", reloaded.text().await.unwrap());
    assert!(
        search(&state).parallel,
        "the open collection took the reload"
    );
    assert_eq!(
        search(&state).metric,
        Metric::Cosine,
        "an open collection keeps the metric it was created with"
    );
    assert!(state.current_config().runtime.search.parallel);

    write_config("  search:\n    parallel: false\n  wal:\n    enabled: false\n");
    let refused = http
        .post(server.url("/api/config/reload"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 400);
    let body = refused.text().await.unwrap();
    assert!(body.contains("runtime.wal.enabled"), "{body}");
    assert!(search(&state).parallel, "a refused reload changes nothing");
    assert!(state.current_config().runtime.search.parallel);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn removed_duplicate_and_rebuild_routes_answer_not_found() {
    let dir = data_dir("removed_routes");
    let server = start(config(&dir)).await;
    let http = reqwest::Client::new();

    let created = http
        .post(server.url("/api/collections/docs/vectors"))
        .json(&serde_json::json!({"vectors": [[1.0, 0.0]], "texts": ["first"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);

    let body = serde_json::json!({"vectors": [[1.0, 0.0]], "min_score": 0.5});
    for (method, path) in [
        (reqwest::Method::POST, "/api/collections/docs/duplicates"),
        (reqwest::Method::GET, "/api/collections/docs/index/stats"),
        (reqwest::Method::POST, "/api/collections/docs/index/rebuild"),
        (
            reqwest::Method::GET,
            "/api/collections/docs/index/rebuild/status",
        ),
    ] {
        let response = http
            .request(method.clone(), server.url(path))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 404, "{method} {path}");
    }

    let compacted = http
        .post(server.url("/api/collections/docs/compact"))
        .send()
        .await
        .unwrap();
    assert_eq!(compacted.status(), 200);

    server.stop().await.unwrap();
}

#[test]
fn the_bearer_scheme_is_case_insensitive_and_others_are_refused() {
    assert_eq!(bearer_token("Bearer abc"), Some("abc"));
    assert_eq!(bearer_token("bearer abc"), Some("abc"));
    assert_eq!(bearer_token("Basic abc"), None);
    assert_eq!(bearer_token("abc"), None);
}

#[test]
fn only_the_exact_key_matches() {
    let key = ApiKey::new("secret-key".to_string()).unwrap();
    assert!(key_matches(&key, "secret-key"));
    assert!(!key_matches(&key, "secret-kez"));
    assert!(!key_matches(&key, "secret-key-longer"));
    assert!(!key_matches(&key, ""));
}

#[test]
fn a_rate_above_one_request_per_nanosecond_is_refused() {
    let at_limit = RateLimitConfig {
        requests_per_second: 1_000_000_000,
        burst: 1,
    };
    assert!(RateLimit::new(&at_limit).is_ok());
    let above = RateLimitConfig {
        requests_per_second: 1_000_000_001,
        burst: 1,
    };
    let error = RateLimit::new(&above).err().expect("the rate is refused");
    assert!(error.contains("requests_per_second"), "{error}");
}

#[test]
fn loopback_addresses_serve_without_a_key() {
    let auth = AuthConfig::default();
    assert!(ensure_not_exposed("127.0.0.1:6333".parse().unwrap(), &auth).is_ok());
    assert!(ensure_not_exposed("[::1]:6333".parse().unwrap(), &auth).is_ok());
}

#[test]
fn an_exposed_address_needs_a_key_or_the_explicit_opt_out() {
    let exposed: SocketAddr = "0.0.0.0:6333".parse().unwrap();
    assert!(ensure_not_exposed(exposed, &AuthConfig::default()).is_err());

    let with_key = AuthConfig {
        api_key: Some(ApiKey::new("key".to_string()).unwrap()),
        ..AuthConfig::default()
    };
    assert!(ensure_not_exposed(exposed, &with_key).is_ok());

    let opted_out = AuthConfig {
        allow_unauthenticated: true,
        ..AuthConfig::default()
    };
    assert!(ensure_not_exposed(exposed, &opted_out).is_ok());
}

#[tokio::test]
async fn a_panicked_inference_shutdown_fails_serve_after_the_checkpoint() {
    let panicked = || async {
        let task: tokio::task::JoinHandle<()> = tokio::task::spawn_blocking(|| panic!("shutdown"));
        task.await
    };
    assert!(shutdown_outcome(Ok(()), Ok(()), Ok(())).is_ok());
    assert!(matches!(
        shutdown_outcome(Ok(()), Ok(()), panicked().await),
        Err(ServeError::InferenceShutdownTask(_))
    ));
    assert!(matches!(
        shutdown_outcome(
            Ok(()),
            Err(ServeError::Checkpoint(vec![])),
            panicked().await
        ),
        Err(ServeError::Checkpoint(_))
    ));
}

/// POST json to path on server and return the status and the parsed body.
async fn post_json(
    http: &reqwest::Client,
    server: &Running,
    path: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let response = http
        .post(server.url(path))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or_default())
}

#[tokio::test]
async fn an_ivf_collection_serves_its_index_nprobe_and_range_search() {
    let dir = data_dir("ivf_routes");
    let mut config = config(&dir);
    config.runtime.search.index = IndexConfig::Ivf(IvfConfig {
        nlist: Some(2),
        nprobe: 1,
        train_after: 4,
        ..IvfConfig::default()
    });
    let server = start(config).await;
    let http = reqwest::Client::new();

    let (status, _) = post_json(
        &http,
        &server,
        "/api/collections/docs/vectors",
        serde_json::json!({
            "vectors": [[1.0, 0.0], [0.9, 0.1], [0.0, 1.0], [0.1, 0.9]],
            "texts": ["a", "b", "c", "d"]
        }),
    )
    .await;
    assert_eq!(status, 200);

    let index: serde_json::Value = http
        .get(server.url("/api/collections/docs/index"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(index["kind"], "ivf");
    assert_eq!(index["nlist"], 2);
    assert_eq!(index["nprobe"], 1);
    let sizes: Vec<u64> = serde_json::from_value(index["list_sizes"].clone()).unwrap();
    assert_eq!(sizes.iter().sum::<u64>(), 4);

    let search =
        |nprobe: u64| serde_json::json!({"vectors": [[1.0, 0.0]], "k": 4, "nprobe": nprobe});
    let (status, body) = post_json(&http, &server, "/api/collections/docs/search", search(1)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["results"][0].as_array().unwrap().len(), 2);
    let (status, body) = post_json(&http, &server, "/api/collections/docs/search", search(2)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["results"][0].as_array().unwrap().len(), 4);
    let (status, body) = post_json(&http, &server, "/api/collections/docs/search", search(3)).await;
    assert_eq!(status, 400, "{body}");

    let (status, body) = post_json(
        &http,
        &server,
        "/api/collections/docs/search/range",
        serde_json::json!({"vectors": [[1.0, 0.0]], "min_score": 0.999, "nprobe": 2}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let hits = body["results"][0].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{body}");
    assert_eq!(hits[0]["text"], "a");

    let (status, body) = post_json(
        &http,
        &server,
        "/api/collections/docs/index/train",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["index"]["nlist"], 2);

    server.stop().await.unwrap();
}

#[tokio::test]
async fn an_exact_collection_refuses_nprobe_and_training_and_serves_range_search() {
    let dir = data_dir("exact_routes");
    let server = start(config(&dir)).await;
    let http = reqwest::Client::new();
    let (status, _) = post_json(
        &http,
        &server,
        "/api/collections/docs/vectors",
        serde_json::json!({"vectors": [[1.0, 0.0], [0.0, 1.0]], "texts": ["a", "b"]}),
    )
    .await;
    assert_eq!(status, 200);

    let index: serde_json::Value = http
        .get(server.url("/api/collections/docs/index"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(index, serde_json::json!({"kind": "exact"}));

    let (status, body) = post_json(
        &http,
        &server,
        "/api/collections/docs/search",
        serde_json::json!({"vectors": [[1.0, 0.0]], "nprobe": 1}),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    let (status, body) = post_json(
        &http,
        &server,
        "/api/collections/docs/index/train",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 400, "{body}");

    let (status, body) = post_json(
        &http,
        &server,
        "/api/collections/docs/search/range",
        serde_json::json!({"vectors": [[1.0, 0.0]], "min_score": 0.5}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["results"][0].as_array().unwrap().len(), 1);

    server.stop().await.unwrap();
}
