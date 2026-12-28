//! Serving the router on a listener until a shutdown signal, then draining and checkpointing.

// starting is easy, stopping is the interesting part. order:
// 1. dont take new connections, let the running ones finish
// 2. took too long? go on anyway
// 3. stop the model
// 4. write everything to disk
// if we just died, the data would still be in the wal, but the next start would have to replay
// it.

use std::future::{Future, IntoFuture};
use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use piramid_core::config::{AuthConfig, API_KEY_ENV};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinError;

use super::rate_limit::RateLimit;
use super::routes::create_router;
use crate::state::SharedState;

/// Period on which idle rate limit buckets are dropped.
const RATE_LIMIT_SWEEP: Duration = Duration::from_secs(60);

/// Why the server did not start, or did not stop cleanly.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// The listener is reachable from other hosts and nothing authenticates requests.
    #[error(
        "refusing to serve {address} without authentication: the address is reachable from other \
         machines and {API_KEY_ENV} is not set. Set {API_KEY_ENV} to the key clients must send, \
         bind a loopback address such as 127.0.0.1:{port} with startup.bind, or set \
         startup.http.auth.allow_unauthenticated: true to serve without a key"
    )]
    Unauthenticated {
        /// The address the listener is bound to.
        address: SocketAddr,
        /// Its port.
        port: u16,
    },
    /// The rate limit settings could not build a limiter.
    #[error("{0}")]
    RateLimit(String),
    /// Accepting or serving connections failed.
    #[error("server: {0}")]
    Io(#[from] std::io::Error),
    /// The checkpoint task did not run to completion.
    #[error("checkpoint at shutdown did not complete: {0}")]
    CheckpointTask(#[source] JoinError),
    /// One or more collections failed to checkpoint at shutdown.
    #[error("checkpoint at shutdown failed for collections: {}", .0.join(", "))]
    Checkpoint(Vec<String>),
    /// The inference shutdown task did not run to completion.
    #[error("inference shutdown task: {0}")]
    InferenceShutdownTask(#[source] JoinError),
}

// the classic mistake: a database open to the whole internet without a password, because somebody
// changed 127.0.0.1 to 0.0.0.0 to "make it work". so we dont start, and the message says exactly
// what to do.
/// Refuses a non-loopback listener when no key is set and the operator has not opted out.
pub fn ensure_not_exposed(address: SocketAddr, auth: &AuthConfig) -> Result<(), ServeError> {
    if address.ip().is_loopback() || auth.api_key.is_some() || auth.allow_unauthenticated {
        return Ok(());
    }
    Err(ServeError::Unauthenticated {
        address,
        port: address.port(),
    })
}

/// Serves until shutdown, then drains in-flight requests and checkpoints every open collection.
pub async fn serve<F>(
    state: SharedState,
    listener: TcpListener,
    shutdown: F,
) -> Result<(), ServeError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let http = state.http_config().clone();
    let address = listener.local_addr()?;
    ensure_not_exposed(address, &http.auth)?;

    let rate_limit = http
        .rate_limit
        .as_ref()
        .map(RateLimit::new)
        .transpose()
        .map_err(ServeError::RateLimit)?;
    let sweeper = rate_limit
        .clone()
        .map(|limit| tokio::spawn(limit.sweep(RATE_LIMIT_SWEEP)));
    let router = create_router(state.clone(), rate_limit.as_ref());

    tracing::info!(
        target: "piramid::http",
        address = %address,
        authenticated = http.auth.api_key.is_some(),
        rate_limited = rate_limit.is_some(),
        "server_listening"
    );
    let served = serve_until_drained(listener, router, shutdown, http.drain_timeout_secs).await;

    if let Some(sweeper) = sweeper {
        sweeper.abort();
    }
    state.initiate_shutdown();
    let inference_shutdown = stop_inference(&state).await;
    let checkpointed = checkpoint(state).await;
    shutdown_outcome(served, checkpointed, inference_shutdown)
}

/// Answers requests until shutdown, then waits for the running ones, at most the drain timeout.
async fn serve_until_drained<F>(
    listener: TcpListener,
    router: Router,
    shutdown: F,
    drain_timeout_secs: u64,
) -> std::io::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    // axum gets the shutdown signal, but it doesnt tell us that it came. and we have to know,
    // because thats when the clock for the drain timeout starts. so we pass it on to ourselves.
    let (shutdown_sender, shutdown_started) = oneshot::channel::<()>();
    let signal = async move {
        shutdown.await;
        let _ = shutdown_sender.send(());
    };
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(signal)
    .into_future();
    tokio::pin!(server);

    tokio::select! {
        // if both are ready at the same time, look at the shutdown signal first.
        biased;
        _ = shutdown_started => {}
        result = &mut server => return result,
    }

    tracing::info!(
        target: "piramid::shutdown",
        drain_timeout_secs = drain_timeout_secs,
        "shutdown_draining"
    );
    let drain_timeout = Duration::from_secs(drain_timeout_secs);
    let Ok(result) = tokio::time::timeout(drain_timeout, &mut server).await else {
        tracing::warn!(
            target: "piramid::shutdown",
            drain_timeout_secs = drain_timeout_secs,
            "shutdown_drain_timeout_elapsed"
        );
        return Ok(());
    };
    result
}

/// Stops the loaded model, if there is one, logging a shutdown that did not finish.
async fn stop_inference(state: &SharedState) -> Result<(), JoinError> {
    let Some(manager) = state.inference.clone() else {
        return Ok(());
    };
    let stopped = tokio::task::spawn_blocking(move || manager.shutdown()).await;
    if let Err(error) = &stopped {
        tracing::error!(
            target: "piramid::shutdown",
            %error,
            "inference_shutdown_task_failed"
        );
    }
    stopped
}

/// Checkpoints and flushes every open collection, logging each failure.
async fn checkpoint(state: SharedState) -> Result<(), ServeError> {
    let failures = tokio::task::spawn_blocking(move || state.checkpoint_all())
        .await
        .map_err(ServeError::CheckpointTask)?;
    if failures.is_empty() {
        tracing::info!(target: "piramid::shutdown", "shutdown_checkpointed");
        return Ok(());
    }
    for (collection, error) in &failures {
        tracing::error!(
            target: "piramid::shutdown",
            collection = collection.as_str(),
            %error,
            "shutdown_checkpoint_failed"
        );
    }
    Err(ServeError::Checkpoint(
        failures.into_iter().map(|(name, _)| name).collect(),
    ))
}

// all three were tried before we come here. we can only report one, so the order is by how bad it
// is.
/// The first failure of serving, checkpointing and inference shutdown, in that order.
pub fn shutdown_outcome(
    served: std::io::Result<()>,
    checkpointed: Result<(), ServeError>,
    inference_shutdown: Result<(), JoinError>,
) -> Result<(), ServeError> {
    served?;
    checkpointed?;
    inference_shutdown.map_err(ServeError::InferenceShutdownTask)
}
