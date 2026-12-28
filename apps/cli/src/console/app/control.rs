//! Starting, stopping and restarting units.

use std::process::{Command as Process, Stdio};
use std::time::Instant;

use super::{App, UnitState};
use crate::console::types::{Command, Focus, Status};
use crate::console::units;

impl App {
    /// Executes a parsed command.
    pub fn run(&mut self, command: Command) {
        match command {
            Command::Quit => self.should_quit = true,
            Command::Start(id) => self.start_by_id(&id),
            Command::Stop(id) => self.stop_by_id(&id),
            Command::Restart(id) => self.restart_by_id(&id),
            Command::Just(args) => self.run_recipe(&args),
            Command::Help => self.help = true,
            Command::Clear => self.current_mut().logs.clear(),
            Command::Unknown(reason) => self.notice = Some(format!("{reason}; try :help")),
        }
    }

    pub(super) fn toggle_selected(&mut self) {
        if self.current().status.is_active() {
            self.stop_selected();
        } else {
            self.start_by_id(&self.current().unit.id.clone());
        }
    }

    pub(super) fn stop_selected(&mut self) {
        self.stop_by_id(&self.current().unit.id.clone());
    }

    pub(super) fn restart_selected(&mut self) {
        self.restart_by_id(&self.current().unit.id.clone());
    }

    pub(super) fn start_by_id(&mut self, id: &str) {
        let Some(index) = self.require_unit(id) else {
            return;
        };
        if self.units[index].status.is_active() {
            self.notice = Some(format!("{id} is already running"));
            return;
        }
        self.selected = index;
        let state = &mut self.units[index];
        match self.runner.start(&state.unit) {
            Ok(()) => {
                state.status = Status::Running;
                state.started_at = Some(Instant::now());
                state.follow = true;
                self.notice = Some(format!("started {id}"));
            }
            Err(error) => {
                state.status = Status::Failed(error.to_string());
                self.notice = Some(error.to_string());
            }
        }
    }

    fn stop_by_id(&mut self, id: &str) {
        let Some(index) = self.require_unit(id) else {
            return;
        };
        if !self.is_running(index) {
            self.notice = Some(format!("{id} is not running"));
            return;
        }
        let state = &mut self.units[index];
        match self.runner.stop(&state.unit) {
            Ok(()) => {
                state.stopping = true;
                self.notice = Some(format!("stopping {id}"));
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
    }

    fn restart_by_id(&mut self, id: &str) {
        let Some(index) = self.require_unit(id) else {
            return;
        };
        if self.is_running(index) {
            // The start waits for the exit to arrive.
            self.units[index].restart_pending = true;
            self.stop_by_id(id);
        } else {
            self.start_by_id(id);
        }
    }

    // so everything in the justfile works, also the things nobody put in the list.
    /// Runs any recipe the catalog does not list, as a task of its own.
    fn run_recipe(&mut self, args: &[String]) {
        if args.is_empty() {
            self.notice = Some("usage: :<recipe> [args]".into());
            return;
        }
        let unit = units::task(args, "ad-hoc");
        let id = unit.id.clone();
        self.selected = match self.index_of(&id) {
            Some(index) => index,
            None => {
                self.units
                    .push(UnitState::new(unit, self.settings.log_lines));
                self.units.len() - 1
            }
        };
        self.focus = Focus::Logs;
        self.start_by_id(&id);
    }

    pub(super) fn open_url(&mut self) {
        let Some(url) = self.current().unit.url.clone() else {
            self.notice = Some("no URL for this unit".into());
            return;
        };
        let url = if url.starts_with("http") {
            url
        } else {
            format!("http://{url}")
        };
        let opened = Process::new("xdg-open")
            .arg(&url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        self.notice = Some(match opened {
            Ok(_) => format!("opened {url}"),
            Err(error) => format!("xdg-open: {error}"),
        });
    }

    /// The index of a unit, telling the user when there is none with that id.
    fn require_unit(&mut self, id: &str) -> Option<usize> {
        let index = self.index_of(id);
        if index.is_none() {
            self.notice = Some(format!("no unit {id:?}"));
        }
        index
    }

    // the status says what we saw last, the runner says what we started. in the moment between
    // "please stop" and the exit only one of the two is right, so ask both.
    fn is_running(&self, index: usize) -> bool {
        let state = &self.units[index];
        state.status.is_active() || self.runner.owns(&state.unit.id)
    }
}
