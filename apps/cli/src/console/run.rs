//! The event loop: terminal setup, the tasks that feed it, and the draw cycle.

// the loop: wait for something to happen, change the state, draw. everything that takes time
// (http, keyboard, timer) runs on the side and sends its result in as an event. so the screen
// never freezes.

use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use crossterm::event::{Event as TermEvent, EventStream, KeyEventKind};
use futures::StreamExt;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::task::JoinHandle;

use crate::console::app::App;
use crate::console::client::Client;
use crate::console::collections::Pending;
use crate::console::settings::Settings;
use crate::console::splash::{self, Splash};
use crate::console::types::{ConfigState, Event, Profile};
use crate::console::{health, ui};
use piramid_core::config::Config;

/// Runs the console over the repo at root.
pub fn run(config: &Config, profile: Profile, root: PathBuf) -> std::io::Result<()> {
    let settings = Settings::from_config(config).map_err(std::io::Error::other)?;
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut app = App::new(settings.clone(), profile, root.clone(), &tx)?;

        // Read once.
        match app.collections.client.version().await {
            Ok(version) => {
                app.collections.version = match version.git_commit {
                    Some(commit) => format!("v{} {commit}", version.version),
                    None => format!("v{}", version.version),
                };
            }
            Err(error) => app.notice = Some(format!("server version unknown: {error}")),
        }

        tokio::spawn(health::poll(
            health::Targets::from_settings(&settings),
            profile == Profile::Developer,
            tx.clone(),
        ));
        tokio::spawn(ticker(tx.clone()));
        let mut input = tokio::spawn(keys(tx.clone()));

        // raw mode means the terminal does nothing by itself anymore, not even new lines. crash
        // without this and your shell is a mess.
        // The terminal is restored before a panic message is printed.
        let original_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            ratatui::restore();
            original_hook(info);
        }));
        let mut terminal = ratatui::init();
        let outcome = match settings.splash {
            true => play_splash(&mut terminal, &mut app, &mut rx).await,
            false => Ok(()),
        };
        let outcome = match outcome {
            Ok(()) => drive(&mut terminal, &mut app, &mut rx, &tx, &mut input).await,
            Err(error) => Err(error),
        };
        app.shutdown();
        ratatui::restore();
        outcome
    })
}

async fn drive(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    rx: &mut mpsc::UnboundedReceiver<Event>,
    tx: &UnboundedSender<Event>,
    input: &mut JoinHandle<()>,
) -> std::io::Result<()> {
    refresh(app, tx);
    fetch_config(app, tx);
    terminal.draw(|frame| ui::draw(frame, app))?;
    while let Some(event) = rx.recv().await {
        app.handle(event);
        // cargo prints hundreds of lines per second. drawing after each one would be too slow, so
        // take them all and draw once.
        // Everything else already queued is drained into one redraw.
        while let Ok(more) = rx.try_recv() {
            app.handle(more);
        }
        if app.should_quit {
            break;
        }
        if let Some(pending) = app.pending_action.take() {
            act(app.collections.client.clone(), tx.clone(), pending);
        }
        if let Some((monitor, program)) = app.handoff.take() {
            let outcome = hand_over(terminal, &program, input, tx).await;
            app.handed_back(monitor, outcome);
        }
        if app.collections.refresh_due() {
            refresh(app, tx);
        }
        if app.config.is_none() {
            fetch_config(app, tx);
        }
        terminal.draw(|frame| ui::draw(frame, app))?;
    }
    Ok(())
}

/// Plays the logo animation, then holds it. Events that arrive meanwhile are handled as usual; a
/// key press skips the rest. A terminal too small for the logo shows nothing.
async fn play_splash(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    rx: &mut mpsc::UnboundedReceiver<Event>,
) -> std::io::Result<()> {
    let splash = Splash::default();
    if !splash.fits(terminal.size()?.into()) {
        return Ok(());
    }
    for index in 0..splash.len() {
        terminal.draw(|frame| splash.draw(frame, index))?;
        let pause = match index + 1 == splash.len() {
            true => splash::HOLD,
            false => splash::FRAME,
        };
        if !wait(app, rx, pause).await {
            break;
        }
    }
    Ok(())
}

/// Handles events for the given time. False when a key was pressed or the channel closed.
async fn wait(app: &mut App, rx: &mut mpsc::UnboundedReceiver<Event>, pause: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + pause;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return true,
            event = rx.recv() => match event {
                Some(Event::Key(_)) | None => return false,
                Some(event) => app.handle(event),
            },
        }
    }
}

/// Runs program in the foreground with the terminal it needs, then takes the terminal back.
async fn hand_over(
    terminal: &mut ratatui::DefaultTerminal,
    program: &Path,
    input: &mut JoinHandle<()>,
    tx: &UnboundedSender<Event>,
) -> std::io::Result<ExitStatus> {
    // htop needs the keyboard now. if we keep reading too, every second key would land with us
    // and not with htop.
    input.abort();
    let _ = (&mut *input).await;
    ratatui::restore();
    let status = tokio::process::Command::new(program).status().await;
    let resumed = resume_terminal(terminal);
    *input = tokio::spawn(keys(tx.clone()));
    resumed?;
    status
}

/// Puts the terminal back into the raw alternate screen the console draws on.
fn resume_terminal(terminal: &mut ratatui::DefaultTerminal) -> std::io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    crossterm::execute!(std::io::stdout(), crossterm::terminal::EnterAlternateScreen)?;
    terminal.clear()
}

/// Redraws on a timer, advancing the elapsed-time counters while nothing else happens.
async fn ticker(tx: UnboundedSender<Event>) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    loop {
        interval.tick().await;
        if tx.send(Event::Tick).is_err() {
            return;
        }
    }
}

async fn keys(tx: UnboundedSender<Event>) {
    let mut stream = EventStream::new();
    while let Some(event) = stream.next().await {
        let mapped = match event {
            Ok(TermEvent::Key(key)) if key.kind == KeyEventKind::Press => Event::Key(key),
            Ok(TermEvent::Resize(_, _)) => Event::Resize,
            Ok(_) => continue,
            // A lost keyboard is reported and shuts the console down.
            Err(error) => Event::InputLost(error.to_string()),
        };
        if tx.send(mapped).is_err() {
            return;
        }
    }
}

// fire and forget. the answer comes back later as an event.
/// Starts a collections refresh.
fn refresh(app: &mut App, tx: &UnboundedSender<Event>) {
    app.collections.refreshing = true;
    let client = app.collections.client.clone();
    let tx = tx.clone();
    tokio::spawn(async move {
        let snapshot = client.snapshot().await;
        let _ = tx.send(Event::Snapshot(Box::new(snapshot)));
    });
}

/// Reads the configuration the server resolved.
fn fetch_config(app: &mut App, tx: &UnboundedSender<Event>) {
    app.config = Some(ConfigState::Loading);
    let client = app.collections.client.clone();
    let tx = tx.clone();
    tokio::spawn(async move {
        let rendered = client.config().await.map_err(|error| error.to_string());
        let _ = tx.send(Event::Config(rendered));
    });
}

/// Runs a confirmed action and reports what it did.
fn act(client: Client, tx: UnboundedSender<Event>, pending: Pending) {
    let name = crate::console::collections::verb(&pending);
    tokio::spawn(async move {
        let outcome = match &pending {
            Pending::Compact(collection) => match client.compact(collection).await {
                Ok(compacted) => Ok(crate::console::collections::compacted_line(
                    collection, &compacted,
                )),
                Err(error) => Err(format!("{name} failed: {error}")),
            },
        };
        let _ = tx.send(Event::Acted(outcome));
    });
}
