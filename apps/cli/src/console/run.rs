//! The event loop: terminal setup, the tasks that feed it, and the draw cycle.

// the loop: wait for something to happen, change the state, draw. everything that takes time
// (http, keyboard, timer) runs on the side and sends its result in as an event. so the screen
// never freezes.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use crossterm::event::{Event as TerminalEvent, EventStream, KeyEventKind};
use futures::StreamExt;
use piramid_core::config::Config;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use crate::console::app::App;
use crate::console::client::Client;
use crate::console::collections::{compacted_line, PendingAction};
use crate::console::settings::Settings;
use crate::console::splash::{self, Splash};
use crate::console::types::{ConfigState, Event, Profile};
use crate::console::{health, ui};

/// Time between two redraws while nothing else happens.
const TICK: Duration = Duration::from_millis(500);

/// Runs the console over the repo at root.
pub fn run(config: &Config, profile: Profile, root: PathBuf) -> std::io::Result<()> {
    let settings = Settings::from_config(config).map_err(std::io::Error::other)?;
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let (event_sender, events) = mpsc::unbounded_channel();
        let mut app = App::new(settings.clone(), profile, root, &event_sender)?;
        read_server_version(&mut app).await;

        tokio::spawn(health::poll(
            health::Targets::from_settings(&settings),
            profile == Profile::Developer,
            event_sender.clone(),
        ));
        tokio::spawn(send_ticks(event_sender.clone()));
        let input = tokio::spawn(read_input(event_sender.clone()));

        restore_terminal_on_panic();
        let mut console = Console {
            terminal: ratatui::init(),
            app,
            events,
            event_sender,
            input,
        };
        let outcome = console.run(settings.splash).await;
        console.app.shutdown();
        ratatui::restore();
        outcome
    })
}

async fn read_server_version(app: &mut App) {
    match app.collections.client.version().await {
        Ok(version) => {
            app.collections.version = match version.git_commit {
                Some(commit) => format!("v{} {commit}", version.version),
                None => format!("v{}", version.version),
            };
        }
        Err(error) => app.notice = Some(format!("server version unknown: {error}")),
    }
}

// raw mode means the terminal does nothing by itself anymore, not even new lines. crash without
// this and your shell is a mess.
/// Restores the terminal before a panic message is printed.
fn restore_terminal_on_panic() {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ratatui::restore();
        original_hook(info);
    }));
}

/// The state, the screen it is drawn on, and the events that change it.
struct Console {
    terminal: DefaultTerminal,
    app: App,
    events: UnboundedReceiver<Event>,
    event_sender: UnboundedSender<Event>,
    /// The task that reads the keyboard.
    input: JoinHandle<()>,
}

impl Console {
    async fn run(&mut self, with_splash: bool) -> std::io::Result<()> {
        if with_splash {
            self.play_splash().await?;
        }
        self.handle_events().await
    }

    /// The loop: handles events and redraws until the console is told to quit.
    async fn handle_events(&mut self) -> std::io::Result<()> {
        self.refresh();
        self.fetch_config();
        self.draw()?;
        while let Some(event) = self.events.recv().await {
            self.app.handle(event);
            // cargo prints hundreds of lines per second. drawing after each one would be too
            // slow, so take them all and draw once.
            // Everything else already queued is drained into one redraw.
            while let Ok(event) = self.events.try_recv() {
                self.app.handle(event);
            }
            if self.app.should_quit {
                break;
            }
            self.start_requested_work().await?;
            self.draw()?;
        }
        Ok(())
    }

    // the state cant do slow things itself, it only writes down what it wants. here we look at
    // the wishes and start the work.
    async fn start_requested_work(&mut self) -> std::io::Result<()> {
        if let Some(action) = self.app.pending_action.take() {
            self.start_action(action);
        }
        if let Some((monitor, program)) = self.app.handoff.take() {
            let outcome = self.hand_over(&program).await;
            self.app.handed_back(monitor, outcome);
        }
        if self.app.collections.refresh_due() {
            self.refresh();
        }
        if self.app.config.is_none() {
            self.fetch_config();
        }
        Ok(())
    }

    fn draw(&mut self) -> std::io::Result<()> {
        self.terminal.draw(|frame| ui::draw(frame, &mut self.app))?;
        Ok(())
    }

    /// Plays the logo animation, then holds it. Events that arrive meanwhile are handled as
    /// usual; a key press skips the rest. A terminal too small for the logo shows nothing.
    async fn play_splash(&mut self) -> std::io::Result<()> {
        let splash = Splash::default();
        if !splash.fits(self.terminal.size()?.into()) {
            return Ok(());
        }
        for index in 0..splash.len() {
            self.terminal.draw(|frame| splash.draw(frame, index))?;
            let is_last = index + 1 == splash.len();
            let pause = if is_last { splash::HOLD } else { splash::FRAME };
            if !self.wait(pause).await {
                break;
            }
        }
        Ok(())
    }

    /// Handles events for the given time. False when a key was pressed or the channel closed.
    async fn wait(&mut self, pause: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + pause;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => return true,
                event = self.events.recv() => match event {
                    Some(Event::Key(_)) | None => return false,
                    Some(event) => self.app.handle(event),
                },
            }
        }
    }

    /// Runs program in the foreground with the terminal it needs, then takes the terminal back.
    async fn hand_over(&mut self, program: &Path) -> std::io::Result<ExitStatus> {
        // htop needs the keyboard now. if we keep reading too, every second key would land with
        // us and not with htop.
        self.input.abort();
        let _ = (&mut self.input).await;
        ratatui::restore();
        let status = tokio::process::Command::new(program).status().await;
        let resumed = self.resume_terminal();
        self.input = tokio::spawn(read_input(self.event_sender.clone()));
        resumed?;
        status
    }

    /// Puts the terminal back into the raw alternate screen the console draws on.
    fn resume_terminal(&mut self) -> std::io::Result<()> {
        crossterm::terminal::enable_raw_mode()?;
        crossterm::execute!(std::io::stdout(), crossterm::terminal::EnterAlternateScreen)?;
        self.terminal.clear()
    }

    // the next three are fire and forget. the answer comes back later as an event.
    /// Starts a collections refresh.
    fn refresh(&mut self) {
        self.app.collections.refreshing = true;
        let client = self.app.collections.client.clone();
        self.send_later(async move { Event::Snapshot(Box::new(client.snapshot().await)) });
    }

    /// Reads the configuration the server resolved.
    fn fetch_config(&mut self) {
        self.app.config = Some(ConfigState::Loading);
        let client = self.app.collections.client.clone();
        self.send_later(async move {
            Event::Config(client.config().await.map_err(|error| error.to_string()))
        });
    }

    /// Runs a confirmed action and reports what it did.
    fn start_action(&self, action: PendingAction) {
        let client = self.app.collections.client.clone();
        self.send_later(async move { Event::Acted(run_action(&client, &action).await) });
    }

    /// Runs work on the side and sends the event it ends with.
    fn send_later(&self, work: impl Future<Output = Event> + Send + 'static) {
        let event_sender = self.event_sender.clone();
        tokio::spawn(async move {
            let _ = event_sender.send(work.await);
        });
    }
}

/// Runs an action on the server. The line to show for it, whether it worked or not.
async fn run_action(client: &Client, action: &PendingAction) -> Result<String, String> {
    match action {
        PendingAction::Compact(collection_name) => match client.compact(collection_name).await {
            Ok(compacted) => Ok(compacted_line(collection_name, &compacted)),
            Err(error) => Err(format!("{} failed: {error}", action.description())),
        },
    }
}

/// Redraws on a timer, advancing the elapsed-time counters while nothing else happens.
async fn send_ticks(event_sender: UnboundedSender<Event>) {
    let mut interval = tokio::time::interval(TICK);
    loop {
        interval.tick().await;
        if event_sender.send(Event::Tick).is_err() {
            return;
        }
    }
}

/// Turns what the terminal reports into events.
async fn read_input(event_sender: UnboundedSender<Event>) {
    let mut terminal_events = EventStream::new();
    while let Some(terminal_event) = terminal_events.next().await {
        let event = match terminal_event {
            Ok(TerminalEvent::Key(key)) if key.kind == KeyEventKind::Press => Event::Key(key),
            Ok(TerminalEvent::Resize(_, _)) => Event::Resize,
            Ok(_) => continue,
            // A lost keyboard is reported and shuts the console down.
            Err(error) => Event::InputLost(error.to_string()),
        };
        if event_sender.send(event).is_err() {
            return;
        }
    }
}
