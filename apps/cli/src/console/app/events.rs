//! What each event changes.

use std::process::ExitStatus;
use std::time::Instant;

use super::App;
use crate::console::client::{ClientError, Snapshot};
use crate::console::device::{Monitor, Sample};
use crate::console::types::{ConfigState, Event, LogLine, Status, Stream};

impl App {
    /// Applies one event.
    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Key(key) => self.on_key(key),
            // nothing to change, but every event ends in a redraw.
            Event::Tick | Event::Resize => {}
            Event::Log { unit, line } => self.append_log(&unit, line),
            Event::Exited { unit, code } => self.on_exited(&unit, code),
            Event::Health(health) => self.health = *health,
            Event::ProbesStopped(reason) => self.probes_stopped = Some(reason),
            Event::Snapshot(result) => self.on_snapshot(*result),
            Event::Acted(Ok(note) | Err(note)) => self.notice = Some(note),
            Event::Config(Ok(yaml)) => self.config = Some(ConfigState::Loaded(yaml)),
            Event::Config(Err(reason)) => self.config = Some(ConfigState::Failed(reason)),
            Event::InputLost(reason) => {
                self.notice = Some(format!("terminal input ended ({reason}); quitting"));
                self.should_quit = true;
            }
        }
    }

    /// Records how a handoff to monitor ended, once the terminal is back.
    pub fn handed_back(&mut self, monitor: Monitor, outcome: std::io::Result<ExitStatus>) {
        let program = monitor.program();
        self.notice = match outcome {
            Ok(status) if status.success() => None,
            Ok(status) => Some(match status.code() {
                Some(code) => format!("{program} exited with {code}"),
                None => format!("{program} was killed by a signal"),
            }),
            Err(error) => Some(format!("{program}: {error}")),
        };
    }

    // one refresh feeds two views. a failed one goes into the graphs too, as a hole.
    fn on_snapshot(&mut self, result: Result<Snapshot, ClientError>) {
        let sample = match &result {
            Ok(snapshot) => Sample::from_metrics(Instant::now(), &snapshot.metrics),
            Err(_) => Sample::unmeasured(Instant::now()),
        };
        self.device.record(sample);
        self.collections.apply_snapshot(result);
    }

    // no code at all = it was killed by a signal, it didnt end by itself.
    fn on_exited(&mut self, id: &str, code: Option<i32>) {
        self.runner.forget(id);
        let Some(index) = self.index_of(id) else {
            return;
        };
        let state = &mut self.units[index];
        let was_stopped_here = std::mem::take(&mut state.stopping);
        let should_restart = std::mem::take(&mut state.restart_pending);
        let (status, note) = if was_stopped_here {
            (Status::Stopped, "stopped".to_owned())
        } else if let Some(code) = code {
            (Status::Exited(code), format!("exited with {code}"))
        } else {
            let reason = "killed by a signal".to_owned();
            (Status::Failed(reason.clone()), reason)
        };
        state.status = status;

        self.append_log(id, LogLine::now(Stream::Meta, note));
        if should_restart {
            self.start_by_id(id);
        }
    }

    /// Writes a line to the log file of a unit and to its pane.
    fn append_log(&mut self, id: &str, line: LogLine) {
        if let Err(error) = self.log_writer.append(id, &line) {
            self.notice = Some(format!("write log: {error}"));
        }
        if let Some(index) = self.index_of(id) {
            self.units[index].logs.push(line);
        }
    }
}
