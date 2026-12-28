//! The piramid binary: subcommand parsing, server startup, and the developer console.

// one binary, two faces: "piramid serve" is the server, and only "piramid" opens the console in
// the terminal.

use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use clap::{Parser, Subcommand};
use piramid::animation;
use piramid::config::StartupConfig;
use piramid::observability;
use piramid::state::AppState;
use piramid::{console, support};
use piramid::{embeddings, http};
use tokio::runtime::Runtime;

/// Piramid, an inference engine for RAG on one GPU
#[derive(Parser)]
#[command(author, version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the server in the foreground: the HTTP API, and the model when inference is enabled
    Serve {
        /// Config file to load, .yaml, .yml or .json. Defaults to CONFIG_FILE when set
        #[arg(long)]
        config: Option<PathBuf>,
        /// Port to bind, replacing the port of startup.bind
        #[arg(long)]
        port: Option<u16>,
        /// Directory holding the collections, replacing startup.data_dir
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },

    /// Write a diagnostic report to attach to a bug report about a serve deployment
    SupportBundle {
        /// Where to write the report
        #[arg(long, short, default_value = "piramid-support-bundle.md")]
        output: PathBuf,
        /// Config file to load, the one serve uses. Defaults to CONFIG_FILE when set
        #[arg(long)]
        config: Option<PathBuf>,
        /// Data directory to inspect, replacing startup.data_dir
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

/// Run action, printing context and exiting 1 on failure.
fn run_or_exit(action: impl FnOnce() -> std::io::Result<()>, context: &str) {
    if let Err(error) = action() {
        eprintln!("{context}: {error}");
        std::process::exit(1);
    }
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Some(Commands::SupportBundle {
            output,
            config,
            data_dir,
        }) => {
            run_or_exit(
                || support_bundle(output, config, data_dir),
                "Failed to write support bundle",
            );
        }
        Some(Commands::Serve {
            config,
            port,
            data_dir,
        }) => {
            // only the logo. it takes under a second and is skipped when nobody is watching (see
            // animate).
            animate();
            let source = config_source(config, port, data_dir);
            let config =
                piramid::config::loader::load_from(&source).unwrap_or_else(exit_on_config_error);
            run_or_exit(|| start_server_inline(config, source), "piramid serve");
        }
        // No subcommand opens the console.
        // no subcommand. are we inside the repo? then you are working on piramid itself, so show
        // the build and test stuff too. otherwise only the views for watching a server.
        None => {
            let config = piramid::config::loader::load().unwrap_or_else(exit_on_config_error);
            let cwd = match std::env::current_dir() {
                Ok(cwd) => cwd,
                Err(error) => {
                    eprintln!("piramid: cannot read the working directory: {error}");
                    std::process::exit(1);
                }
            };
            let (profile, root) = match console::settings::repo_root(&cwd) {
                Some(root) => (console::types::Profile::Developer, root),
                None => (console::types::Profile::Production, cwd),
            };
            run_or_exit(
                || console::run(&config, profile, root),
                "Failed to start the console",
            );
        }
    }
}

/// Report a configuration failure and exit.
fn exit_on_config_error<T>(error: piramid::error::ConfigError) -> T {
    eprintln!("piramid: {error}");
    std::process::exit(1);
}

/// The configuration source the command-line flags name.
fn config_source(
    file: Option<PathBuf>,
    port: Option<u16>,
    data_dir: Option<PathBuf>,
) -> piramid::config::loader::ConfigSource {
    piramid::config::loader::ConfigSource {
        file,
        port,
        data_dir: data_dir.map(|dir| dir.to_string_lossy().into_owned()),
    }
}

fn support_bundle(
    output: PathBuf,
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
) -> std::io::Result<()> {
    let source = config_source(config, None, data_dir);
    let config = piramid::config::loader::load_from(&source).unwrap_or_else(exit_on_config_error);
    let config_file = source
        .file
        .clone()
        .or_else(|| std::env::var_os("CONFIG_FILE").map(PathBuf::from));

    let bundle = support::Bundle {
        config: &config,
        config_file: config_file.as_deref(),
    };
    support::write(&bundle, &output)?;
    println!("wrote {}", output.display());
    println!("Review it before sharing. It contains your configuration and collection names.");
    Ok(())
}

// the order is on purpose: logs first, so we see everything after it. then the threads, the
// embedder, the gpu, the model, and the port at the very end. so when the port is open the server
// can really answer, and not "wait, still loading".
fn start_server_inline(
    config: piramid::config::Config,
    source: piramid::config::loader::ConfigSource,
) -> std::io::Result<()> {
    let rt = Runtime::new().map_err(std::io::Error::other)?;
    rt.block_on(async {
        let _observability =
            observability::install(config.startup.logging, &config.startup.telemetry)
                .map_err(std::io::Error::other)?;
        init_thread_pool(&config.startup)?;
        if config.startup.logging.config {
            tracing::info!(
                target: "piramid::config",
                config = ?config,
                "using_configuration"
            );
        }

        let embeddings = match &config.startup.embedding {
            Some(embedding) => {
                embeddings::EmbeddingsManager::from_config(embedding).map_err(|error| {
                    std::io::Error::other(format!(
                        "embedding provider configured but failed to initialize: {error}"
                    ))
                })?
            }
            None => embeddings::EmbeddingsManager::disabled(),
        };
        let gpu = if config.startup.hardware.gpu_enabled() {
            let hardware = config.startup.hardware;
            // opening the gpu waits a lot, so do it on a thread that is made for waiting.
            let manager = tokio::task::spawn_blocking(move || open_gpu(&hardware))
                .await
                .map_err(std::io::Error::other)??;
            Some(std::sync::Arc::new(manager))
        } else {
            None
        };
        let inference = if config.runtime.inference.enabled {
            let inference_config = config.runtime.inference.clone();
            let hardware = config.startup.hardware;
            let device = gpu.clone();
            let manager = tokio::task::spawn_blocking(move || {
                piramid::inference::InferenceManager::load(
                    &inference_config,
                    &hardware,
                    device.as_deref(),
                    // the place where a real fusion hook would be plugged in one day.
                    std::sync::Arc::new(piramid::fusion::NoopRetrievalHook),
                )
            })
            .await
            .map_err(std::io::Error::other)?
            .map_err(|error| std::io::Error::other(format!("model failed to load: {error}")))?;
            Some(std::sync::Arc::new(manager))
        } else {
            None
        };
        let addr = config.startup.bind.clone();
        let data_dir = config.startup.data_dir.clone();
        let mut state = AppState::new(config, embeddings)
            .map_err(std::io::Error::other)?
            .with_config_source(source);
        if let Some(manager) = gpu {
            state = state.with_gpu(manager);
        }
        if let Some(manager) = inference {
            state = state
                .with_inference(manager)
                .map_err(std::io::Error::other)?;
        }
        let state = std::sync::Arc::new(state);

        tracing::info!(
            target: "piramid::config",
            address = addr.as_str(),
            data_dir = data_dir.as_str(),
            "server_starting"
        );
        let shutdown = shutdown_signal()?;
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|error| std::io::Error::other(format!("bind {addr} failed: {error}")))?;
        http::serve::serve(state, listener, shutdown)
            .await
            .map_err(std::io::Error::other)
    })
}

/// Open the configured device with its memory budget and serve the gpu execution mode from it.
fn open_gpu(
    hardware: &piramid::config::HardwareConfig,
) -> std::io::Result<piramid::gpu::GpuManager> {
    let vram = hardware.vram;
    let settings = piramid::gpu::BudgetSettings {
        limit_bytes: hardware.gpu_memory_budget_bytes,
        reserve_bytes: hardware.gpu.reserve_bytes,
        shares: vram.enabled.then_some(piramid::gpu::PoolShares {
            weights: vram.weights_ratio,
            kv_cache: vram.kv_ratio,
            vectors: vram.vectors_ratio,
        }),
    };
    let manager =
        piramid::gpu::GpuManager::open(hardware.gpu.device_ordinal, settings, hardware.gpu.streams)
            .map_err(|error| std::io::Error::other(format!("startup.hardware: {error}")))?;
    install_gpu(&manager, hardware.gpu.distance_block_size)?;
    Ok(manager)
}

#[cfg(feature = "gpu-cuda")]
fn install_gpu(manager: &piramid::gpu::GpuManager, block_size: u32) -> std::io::Result<()> {
    piramid::compute::strategies::install_gpu(manager, block_size)
        .map_err(|error| std::io::Error::other(format!("startup.hardware.gpu: {error}")))
}

#[cfg(not(feature = "gpu-cuda"))]
fn install_gpu(_manager: &piramid::gpu::GpuManager, _block_size: u32) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "startup.hardware.profile: gpu needs a build with the gpu-cuda feature",
    ))
}

// SIGINT = you pressed ctrl+c. SIGTERM = somebody else (docker, systemd) says "please stop". both
// should end the same clean way.
/// A future that completes on the first SIGINT or SIGTERM.
#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()>> {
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
fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()>> {
    Ok(async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(target: "piramid::shutdown", %error, "shutdown_signal_failed");
        }
    })
}

/// Build the global rayon pool. Called once, before any collection opens.
fn init_thread_pool(startup: &StartupConfig) -> std::io::Result<()> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(startup.num_threads())
        .build_global()
        .map_err(|error| std::io::Error::other(format!("startup.threads: {error}")))
}

fn animate() {
    // The splash is skipped when stdout is not a terminal.
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return;
    }
    // secret words for the terminal: clear everything, go to the top left, hide the cursor.
    print!("\x1b[2J\x1b[H\x1b[?25l");
    let _ = std::io::stdout().flush();

    for (i, frame) in animation::CLI_FRAMES.iter().enumerate() {
        print!("\x1b[H{frame}");
        let _ = std::io::stdout().flush();
        thread::sleep(Duration::from_millis(45));
        if i > 12 {
            break;
        }
    }

    print!("\x1b[2J\x1b[H\n\x1b[?25h");
    let _ = std::io::stdout().flush();
}
