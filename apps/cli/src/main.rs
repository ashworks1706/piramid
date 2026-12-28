//! The piramid binary: subcommand parsing, server startup, and the developer console.

// one binary, two faces: "piramid serve" is the server, and only "piramid" opens the console in
// the terminal.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::thread;

use clap::{Parser, Subcommand};
use piramid::animation::CLI_FRAMES;
use piramid::config::loader::{self, ConfigSource};
use piramid::config::Config;
use piramid::console::settings::repo_root;
use piramid::console::splash;
use piramid::console::types::Profile;
use piramid::error::ConfigError;
use piramid::{console, support};

mod server;

/// How many frames of the logo serve shows. The rest are for the console.
const SERVE_FRAMES: usize = 14;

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

fn main() {
    let cli = Cli::parse();
    let (outcome, context) = match cli.command {
        Some(Commands::Serve {
            config,
            port,
            data_dir,
        }) => {
            let source = config_source(config, port, data_dir);
            (serve(source), "piramid serve")
        }
        Some(Commands::SupportBundle {
            output,
            config,
            data_dir,
        }) => {
            let source = config_source(config, None, data_dir);
            (
                write_support_bundle(output, source),
                "Failed to write support bundle",
            )
        }
        // No subcommand opens the console.
        None => (open_console(), "Failed to start the console"),
    };
    if let Err(error) = outcome {
        exit_with(&format!("{context}: {error}"));
    }
}

fn serve(source: ConfigSource) -> std::io::Result<()> {
    // only the logo. it takes under a second and is skipped when nobody is watching (see
    // play_logo).
    play_logo();
    let config = config_or_exit(loader::load_from(&source));
    server::run(config, source)
}

// are we inside the repo? then you are working on piramid itself, so show the build and test
// stuff too. otherwise only the views for watching a server.
fn open_console() -> std::io::Result<()> {
    let config = config_or_exit(loader::load());
    let working_dir = std::env::current_dir().unwrap_or_else(|error| {
        exit_with(&format!(
            "piramid: cannot read the working directory: {error}"
        ))
    });
    let (profile, root) = match repo_root(&working_dir) {
        Some(root) => (Profile::Developer, root),
        None => (Profile::Production, working_dir),
    };
    console::run(&config, profile, root)
}

fn write_support_bundle(output: PathBuf, source: ConfigSource) -> std::io::Result<()> {
    let config = config_or_exit(loader::load_from(&source));
    let config_file = source
        .file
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

/// The configuration source the command-line flags name.
fn config_source(
    file: Option<PathBuf>,
    port: Option<u16>,
    data_dir: Option<PathBuf>,
) -> ConfigSource {
    ConfigSource {
        file,
        port,
        data_dir: data_dir.map(|dir| dir.to_string_lossy().into_owned()),
    }
}

/// The configuration, or an exit that says what is wrong with it.
fn config_or_exit(config: Result<Config, ConfigError>) -> Config {
    config.unwrap_or_else(|error| exit_with(&format!("piramid: {error}")))
}

fn exit_with(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

/// Plays the start of the logo animation. Skipped when stdout is not a terminal.
fn play_logo() {
    if !std::io::stdout().is_terminal() {
        return;
    }
    // secret words for the terminal: clear everything, go to the top left, hide the cursor.
    print_now("\x1b[2J\x1b[H\x1b[?25l");
    for frame in CLI_FRAMES.iter().take(SERVE_FRAMES) {
        print_now(&format!("\x1b[H{frame}"));
        thread::sleep(splash::FRAME);
    }
    print_now("\x1b[2J\x1b[H\n\x1b[?25h");
}

// stdout normally waits for a full line. an animation has none, so push it out by hand.
fn print_now(text: &str) {
    print!("{text}");
    let _ = std::io::stdout().flush();
}
