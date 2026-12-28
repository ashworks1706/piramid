//! Starting the server: everything it needs is loaded, in order, before the port opens.

use std::future::Future;
use std::io;
use std::sync::Arc;

use piramid::config::loader::ConfigSource;
use piramid::config::{Config, HardwareConfig, StartupConfig};
use piramid::embeddings::EmbeddingsManager;
use piramid::fusion::NoopRetrievalHook;
use piramid::gpu::{BudgetSettings, GpuManager, PoolShares};
use piramid::http::serve::serve;
use piramid::inference::InferenceManager;
use piramid::observability;
use piramid::state::AppState;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;

/// Runs the server in the foreground until it is told to stop.
pub fn run(config: Config, source: ConfigSource) -> io::Result<()> {
    Runtime::new()?.block_on(start(config, source))
}

// the order is on purpose: logs first, so we see everything after it. then the threads, the
// embedder, the gpu, the model, and the port at the very end. so when the port is open the server
// can really answer, and not "wait, still loading".
async fn start(config: Config, source: ConfigSource) -> io::Result<()> {
    // this one has to live until the end. when its dropped, the logs are flushed and stop.
    let _observability = observability::install(config.startup.logging, &config.startup.telemetry)
        .map_err(io::Error::other)?;
    init_thread_pool(&config.startup)?;
    if config.startup.logging.config {
        tracing::info!(target: "piramid::config", config = ?config, "using_configuration");
    }

    let address = config.startup.bind.clone();
    let data_dir = config.startup.data_dir.clone();
    let state = Arc::new(load_state(config, source).await?);

    tracing::info!(
        target: "piramid::config",
        address = address.as_str(),
        data_dir = data_dir.as_str(),
        "server_starting"
    );
    let shutdown = shutdown_signal()?;
    let listener = TcpListener::bind(&address)
        .await
        .map_err(|error| io::Error::other(format!("bind {address} failed: {error}")))?;
    serve(state, listener, shutdown)
        .await
        .map_err(io::Error::other)
}

/// The embedding provider, the GPU and the model the configuration asks for, in one state.
async fn load_state(config: Config, source: ConfigSource) -> io::Result<AppState> {
    let embeddings = load_embeddings(&config)?;
    let gpu = load_gpu(&config).await?;
    let inference = load_inference(&config, gpu.clone()).await?;

    let mut state = AppState::new(config, embeddings)
        .map_err(io::Error::other)?
        .with_config_source(source);
    if let Some(gpu) = gpu {
        state = state.with_gpu(gpu);
    }
    if let Some(inference) = inference {
        state = state.with_inference(inference).map_err(io::Error::other)?;
    }
    Ok(state)
}

fn load_embeddings(config: &Config) -> io::Result<EmbeddingsManager> {
    let Some(embedding) = &config.startup.embedding else {
        return Ok(EmbeddingsManager::disabled());
    };
    EmbeddingsManager::from_config(embedding).map_err(|error| {
        io::Error::other(format!(
            "embedding provider configured but failed to initialize: {error}"
        ))
    })
}

async fn load_gpu(config: &Config) -> io::Result<Option<Arc<GpuManager>>> {
    let hardware = config.startup.hardware;
    if !hardware.gpu_enabled() {
        return Ok(None);
    }
    let manager = run_blocking(move || open_gpu(&hardware)).await??;
    Ok(Some(Arc::new(manager)))
}

async fn load_inference(
    config: &Config,
    gpu: Option<Arc<GpuManager>>,
) -> io::Result<Option<Arc<InferenceManager>>> {
    if !config.runtime.inference.enabled {
        return Ok(None);
    }
    let inference = config.runtime.inference.clone();
    let hardware = config.startup.hardware;
    let manager = run_blocking(move || {
        // the place where a real fusion hook would be plugged in one day.
        let hook = Arc::new(NoopRetrievalHook);
        InferenceManager::load(&inference, &hardware, gpu.as_deref(), hook)
    })
    .await?
    .map_err(|error| io::Error::other(format!("model failed to load: {error}")))?;
    Ok(Some(Arc::new(manager)))
}

// opening the gpu and reading a model waits a lot, so do it on a thread that is made for waiting.
async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)
}

/// Open the configured device with its memory budget and serve the gpu execution mode from it.
fn open_gpu(hardware: &HardwareConfig) -> io::Result<GpuManager> {
    let HardwareConfig { gpu, vram, .. } = hardware;
    let budget = BudgetSettings {
        limit_bytes: hardware.gpu_memory_budget_bytes,
        reserve_bytes: gpu.reserve_bytes,
        shares: vram.enabled.then_some(PoolShares {
            weights: vram.weights_ratio,
            kv_cache: vram.kv_ratio,
            vectors: vram.vectors_ratio,
        }),
    };
    let manager = GpuManager::open(gpu.device_ordinal, budget, gpu.streams)
        .map_err(|error| io::Error::other(format!("startup.hardware: {error}")))?;
    install_gpu(&manager, gpu.distance_block_size)?;
    Ok(manager)
}

#[cfg(feature = "gpu-cuda")]
fn install_gpu(manager: &GpuManager, block_size: u32) -> io::Result<()> {
    piramid::compute::strategies::install_gpu(manager, block_size)
        .map_err(|error| io::Error::other(format!("startup.hardware.gpu: {error}")))
}

#[cfg(not(feature = "gpu-cuda"))]
fn install_gpu(_manager: &GpuManager, _block_size: u32) -> io::Result<()> {
    Err(io::Error::other(
        "startup.hardware.profile: gpu needs a build with the gpu-cuda feature",
    ))
}

/// Build the global rayon pool. Called once, before any collection opens.
fn init_thread_pool(startup: &StartupConfig) -> io::Result<()> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(startup.num_threads())
        .build_global()
        .map_err(|error| io::Error::other(format!("startup.threads: {error}")))
}

// SIGINT = you pressed ctrl+c. SIGTERM = somebody else (docker, systemd) says "please stop". both
// should end the same clean way.
/// A future that completes on the first SIGINT or SIGTERM.
#[cfg(unix)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        let name = tokio::select! {
            _ = interrupt.recv() => "SIGINT",
            _ = terminate.recv() => "SIGTERM",
        };
        tracing::info!(target: "piramid::shutdown", signal = name, "shutdown_signal_received");
    })
}

/// A future that completes on the first Ctrl-C.
#[cfg(not(unix))]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    Ok(async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(target: "piramid::shutdown", %error, "shutdown_signal_failed");
        }
    })
}
