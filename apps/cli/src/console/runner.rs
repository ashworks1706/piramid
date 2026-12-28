//! Starts, stops and streams the output of units.

// "just serve" starts cargo, and cargo starts piramid. so its a whole family of processes. if you
// only kill the first one, the server keeps running and holds the port.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command as StdCommand, Stdio};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::UnboundedSender;

use crate::console::types::{Event, LogLine, RunnerError, Stream, Unit};

/// Owns the children the console started.
pub struct Runner {
    root: PathBuf,
    event_sender: UnboundedSender<Event>,
    /// Process-group ids of host processes and tasks, by unit id.
    groups: HashMap<String, u32>,
}

impl Runner {
    /// A runner working from the repo root.
    pub fn new(root: PathBuf, event_sender: UnboundedSender<Event>) -> Self {
        Self {
            root,
            event_sender,
            groups: HashMap::new(),
        }
    }

    // setsid = the child gets its own group, and everything it starts is in that group too. then
    // we can stop all of them with one signal.
    /// Starts a unit in its own process group. Both of its outputs arrive as log lines, and its
    /// exit as an event.
    pub fn start(&mut self, unit: &Unit) -> Result<(), RunnerError> {
        let mut command = Command::new("setsid");
        command.arg("just").args(&unit.args);
        let output = UnitOutput {
            unit_id: unit.id.clone(),
            event_sender: self.event_sender.clone(),
        };

        let mut child = self.spawn(command, &output)?;
        let Some(group_id) = child.id() else {
            let _ = child.start_kill();
            return Err(not_tracked_error(&unit.id));
        };
        self.groups.insert(unit.id.clone(), group_id);
        tokio::spawn(report_exit(child, output));
        Ok(())
    }

    /// Stops a unit by sending SIGTERM to its process group.
    pub fn stop(&mut self, unit: &Unit) -> Result<(), RunnerError> {
        let group_id = self
            .groups
            .remove(&unit.id)
            .ok_or_else(|| not_tracked_error(&unit.id))?;
        let output = UnitOutput {
            unit_id: unit.id.clone(),
            event_sender: self.event_sender.clone(),
        };
        output.send_note(format!("stopping process group {group_id}"));

        let mut command = Command::from(terminate_command(group_id));
        command.spawn().map_err(|source| RunnerError::Spawn {
            command: command_line(command.as_std()),
            source,
        })?;
        Ok(())
    }

    /// Whether a host process or task started here is still tracked.
    pub fn owns(&self, unit_id: &str) -> bool {
        self.groups.contains_key(unit_id)
    }

    /// Drops the record of a process group after its child exited.
    pub fn forget(&mut self, unit_id: &str) {
        self.groups.remove(unit_id);
    }

    /// Kills every host process and task.
    pub fn shutdown(&mut self) {
        for group_id in self.groups.values() {
            let _ = terminate_command(*group_id).status();
        }
        self.groups.clear();
    }

    /// Starts the command, and sends what it prints to output.
    fn spawn(&self, mut command: Command, output: &UnitOutput) -> Result<Child, RunnerError> {
        let command_line = command_line(command.as_std());
        command
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false)
            .env("CARGO_TERM_COLOR", "never")
            .env("NO_COLOR", "1");
        let mut child = command.spawn().map_err(|source| RunnerError::Spawn {
            command: command_line.clone(),
            source,
        })?;
        output.send_note(format!("$ {command_line}"));

        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(stream_lines(stdout, Stream::Out, output.clone()));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(stream_lines(stderr, Stream::Err, output.clone()));
        }
        Ok(child)
    }
}

/// Where everything about one running unit is sent.
#[derive(Clone)]
struct UnitOutput {
    unit_id: String,
    event_sender: UnboundedSender<Event>,
}

impl UnitOutput {
    /// Sends one line. False when the console is gone.
    fn send_line(&self, stream: Stream, text: String) -> bool {
        let event = Event::Log {
            unit: self.unit_id.clone(),
            line: LogLine::now(stream, text),
        };
        self.event_sender.send(event).is_ok()
    }

    /// Sends a line the console wrote itself, and not the unit.
    fn send_note(&self, text: String) {
        self.send_line(Stream::Meta, text);
    }
}

/// Waits for the child to end and reports how it did.
async fn report_exit(mut child: Child, output: UnitOutput) {
    let code = match child.wait().await {
        Ok(status) => status.code(),
        Err(error) => {
            output.send_note(format!("wait failed: {error}"));
            None
        }
    };
    let _ = output.event_sender.send(Event::Exited {
        unit: output.unit_id,
        code,
    });
}

/// Sends every line of one output pipe until it closes.
async fn stream_lines(pipe: impl AsyncRead + Unpin, stream: Stream, output: UnitOutput) {
    let mut lines = BufReader::new(pipe).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(text)) => {
                if !output.send_line(stream, sanitize_line(&text)) {
                    return;
                }
            }
            Ok(None) => return,
            // A capture failure is reported into the pane.
            Err(error) => {
                output.send_note(format!("log capture ended: {error}"));
                return;
            }
        }
    }
}

/// The command that asks a whole process group to stop.
fn terminate_command(group_id: u32) -> StdCommand {
    let mut command = StdCommand::new("kill");
    // the minus in front of the number means "the whole group" and not "this one process". and
    // TERM asks nicely, so the server can still save.
    command
        .args(["-TERM", "--", &format!("-{group_id}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// A command as you would type it.
fn command_line(command: &StdCommand) -> String {
    let mut parts = vec![command.get_program().to_string_lossy()];
    parts.extend(command.get_args().map(|arg| arg.to_string_lossy()));
    parts.join(" ")
}

fn not_tracked_error(unit_id: &str) -> RunnerError {
    RunnerError::NotTracked {
        unit: unit_id.to_owned(),
    }
}

// programs send colors as hidden codes like \x1b[31m. in our own screen they would destroy the
// drawing.
/// Strips escape sequences from child output, leaving plain text.
pub fn sanitize_line(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\x1b' {
            // the code goes on until the first letter: \x1b[31m ends at the m.
            if characters.next_if_eq(&'[').is_some() {
                characters.by_ref().find(char::is_ascii_alphabetic);
            }
            continue;
        }
        // Tab is the only control character a pane keeps.
        if character == '\t' || !character.is_control() {
            text.push(character);
        }
    }
    text
}
