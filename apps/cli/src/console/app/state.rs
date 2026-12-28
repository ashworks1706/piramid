//! What the console knows at any moment.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedSender;

use crate::console::client::Client;
use crate::console::collections::{Collections, PendingAction};
use crate::console::device::{DeviceView, Monitor};
use crate::console::logs::{LogBuffer, LogWriter};
use crate::console::runner::Runner;
use crate::console::settings::Settings;
use crate::console::types::{ConfigState, Event, Focus, Health, Mode, Profile, Status, Unit, View};
use crate::console::units;

/// How long one request to the watched server may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// A catalog entry plus what the console knows about it right now.
pub struct UnitState {
    /// The catalog entry.
    pub unit: Unit,
    /// Lifecycle.
    pub status: Status,
    /// Captured output.
    pub logs: LogBuffer,
    /// First visible line when not following.
    pub scroll: usize,
    /// Pin the view to the newest line.
    pub follow: bool,
    /// When it was last started here.
    pub started_at: Option<Instant>,
    // why not stop and start right away? the old one still has the port for a moment, and the new
    // one would crash with "address already in use". so remember it, and start when the exit
    // event comes.
    /// Start again once the current instance has exited.
    pub(super) restart_pending: bool,
    // a killed process looks the same as a crashed one. this is how we tell them apart.
    /// The console asked it to stop, and the exit that follows is not a failure.
    pub(super) stopping: bool,
}

impl UnitState {
    pub(super) fn new(unit: Unit, log_lines: NonZeroUsize) -> Self {
        Self {
            unit,
            status: Status::Stopped,
            logs: LogBuffer::new(log_lines),
            scroll: 0,
            follow: true,
            started_at: None,
            restart_pending: false,
            stopping: false,
        }
    }
}

/// All console state.
pub struct App {
    /// How much of the repo this console can drive.
    pub profile: Profile,
    /// The view keys act on.
    pub view: View,
    /// Collections on a running server.
    pub collections: Collections,
    /// Host readings of the server over time.
    pub device: DeviceView,
    /// A process monitor confirmed as runnable, for the loop to hand the terminal to.
    pub handoff: Option<(Monitor, PathBuf)>,
    /// The resolved configuration. None until it is requested, and again after a reload key.
    pub config: Option<ConfigState>,
    /// First visible line of the config view.
    pub config_scroll: usize,
    pub(super) settings: Settings,
    pub(super) runner: Runner,
    pub(super) log_writer: LogWriter,
    /// Units in sidebar order.
    pub units: Vec<UnitState>,
    /// Index into units.
    pub selected: usize,
    /// Input mode.
    pub mode: Mode,
    /// Pane keys act on.
    pub focus: Focus,
    /// The command or search line being typed.
    pub input: String,
    /// Active log search.
    pub search: String,
    /// Line index of the current search hit.
    pub search_hit: Option<usize>,
    /// Latest probes.
    pub health: Health,
    /// Why the probes are not running, if they are not.
    pub probes_stopped: Option<String>,
    /// The help overlay is open.
    pub help: bool,
    /// One-line notice in the status bar.
    pub notice: Option<String>,
    /// Rows the log pane had at the last draw; drives paging.
    pub log_rows: usize,
    /// Set by the quit key and the quit command.
    pub should_quit: bool,
    /// An action the collections view confirmed, for the loop to dispatch.
    pub pending_action: Option<PendingAction>,
    /// First half of a two-key chord such as gg.
    pub(super) pending_key: Option<char>,
}

impl App {
    /// A console over the repo at root.
    pub fn new(
        settings: Settings,
        profile: Profile,
        root: PathBuf,
        event_sender: &UnboundedSender<Event>,
    ) -> std::io::Result<Self> {
        let log_writer = LogWriter::new(settings.log_dir_under(&root))?;
        let units = units::catalog(&settings.serve_url)
            .into_iter()
            .map(|unit| UnitState::new(unit, settings.log_lines))
            .collect();
        let client = Client::new(
            &settings.base_url,
            REQUEST_TIMEOUT,
            settings.api_key.clone(),
        )
        .map_err(std::io::Error::other)?;
        Ok(Self {
            profile,
            view: profile
                .views()
                .first()
                .copied()
                .unwrap_or(View::Collections),
            collections: Collections::new(client, settings.refresh),
            device: DeviceView::new(&settings.base_url),
            handoff: None,
            config: None,
            config_scroll: 0,
            runner: Runner::new(root, event_sender.clone()),
            settings,
            log_writer,
            units,
            selected: 0,
            mode: Mode::Normal,
            focus: Focus::Units,
            input: String::new(),
            search: String::new(),
            search_hit: None,
            health: Health::default(),
            probes_stopped: None,
            help: false,
            notice: None,
            log_rows: 20,
            should_quit: false,
            pending_action: None,
            pending_key: None,
        })
    }

    /// Server location, for the status bar.
    pub fn base_url(&self) -> &str {
        &self.settings.base_url
    }

    /// Website location, for the status bar.
    pub fn web_url(&self) -> &str {
        &self.settings.web_url
    }

    /// The selected unit.
    pub fn current(&self) -> &UnitState {
        let index = self.selected.min(self.units.len().saturating_sub(1));
        &self.units[index]
    }

    pub(super) fn current_mut(&mut self) -> &mut UnitState {
        let index = self.selected.min(self.units.len().saturating_sub(1));
        &mut self.units[index]
    }

    pub(super) fn index_of(&self, id: &str) -> Option<usize> {
        self.units.iter().position(|state| state.unit.id == id)
    }

    /// Kills host processes before the terminal is restored.
    pub fn shutdown(&mut self) {
        self.runner.shutdown();
    }
}
