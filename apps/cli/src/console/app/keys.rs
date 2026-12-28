//! The key map: which key does what, per mode and view.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{parse_command, App};
use crate::console::collections::Reply;
use crate::console::device::Monitor;
use crate::console::types::{Command, Focus, Mode, View};

impl App {
    pub(super) fn on_key(&mut self, key: KeyEvent) {
        self.notice = None;
        if self.help {
            self.help = false;
            return;
        }
        match self.mode {
            Mode::Normal => self.on_normal_key(key),
            Mode::Command | Mode::Search => self.on_typing_key(key),
        }
    }

    // first the keys that work everywhere, then the ones of the view you are looking at.
    fn on_normal_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('c') if has_ctrl(key) => self.should_quit = true,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char(digit @ '1'..='9') => self.select_view(digit),
            _ => match self.view {
                View::Units => self.on_units_key(key),
                View::Collections => self.on_collections_key(key),
                View::Config => self.on_config_key(key),
                View::Device => self.on_device_key(key),
            },
        }
    }

    fn on_units_key(&mut self, key: KeyEvent) {
        // gg like in vim: the first g is only remembered. take() also forgets it, so g then j
        // then g is not gg.
        let is_second_g = self.pending_key.take() == Some('g');
        let half_page = self.log_rows / 2;
        match key.code {
            KeyCode::Esc => self.notice = None,
            KeyCode::Char('j') | KeyCode::Down => self.move_down(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_up(1),
            KeyCode::Char('d') if has_ctrl(key) => self.move_down(half_page),
            KeyCode::Char('u') if has_ctrl(key) => self.move_up(half_page),
            KeyCode::Char('g') if is_second_g => self.move_to_top(),
            KeyCode::Char('g') => self.pending_key = Some('g'),
            KeyCode::Char('G') => self.move_to_bottom(),
            KeyCode::Enter | KeyCode::Char('s') => self.toggle_selected(),
            KeyCode::Char('x') => self.stop_selected(),
            KeyCode::Char('r') => self.restart_selected(),
            KeyCode::Char('h') | KeyCode::Left => self.focus = Focus::Units,
            KeyCode::Char('l') | KeyCode::Right => self.focus = Focus::Logs,
            KeyCode::Tab => self.cycle_focus(),
            KeyCode::Char('C') => self.run(Command::Clear),
            KeyCode::Char('o') => self.open_url(),
            KeyCode::Char(':') => self.start_typing(Mode::Command),
            KeyCode::Char('/') => {
                self.focus = Focus::Logs;
                self.start_typing(Mode::Search);
            }
            KeyCode::Char('n') => self.search_step(false),
            KeyCode::Char('N') => self.search_step(true),
            _ => {}
        }
    }

    fn on_collections_key(&mut self, key: KeyEvent) {
        match self.collections.on_key(key) {
            Reply::Nothing => {}
            Reply::Notice(note) => self.notice = Some(note),
            Reply::Dispatch(pending) => {
                self.notice = Some(format!("{} running", pending.description()));
                self.pending_action = Some(pending);
            }
        }
    }

    fn on_config_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.config_scroll += 1,
            KeyCode::Char('k') | KeyCode::Up => {
                self.config_scroll = self.config_scroll.saturating_sub(1);
            }
            KeyCode::Char('g') => self.config_scroll = 0,
            KeyCode::Char('R') => self.config = None,
            KeyCode::Esc => self.notice = None,
            _ => {}
        }
    }

    fn on_device_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('h') => self.request_handoff(Monitor::Htop),
            KeyCode::Char('n') => self.request_handoff(Monitor::Nvtop),
            KeyCode::Char('R') => self.collections.last_refresh = None,
            KeyCode::Esc => self.notice = None,
            _ => {}
        }
    }

    fn start_typing(&mut self, mode: Mode) {
        self.mode = mode;
        self.input.clear();
    }

    /// A key while a command or a search is being typed.
    fn on_typing_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Enter => self.submit_input(),
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Char('u') if has_ctrl(key) => self.input.clear(),
            KeyCode::Char(character) => self.input.push(character),
            _ => {}
        }
    }

    fn submit_input(&mut self) {
        let text = std::mem::take(&mut self.input);
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        if mode == Mode::Command {
            self.run(parse_command(&text));
        } else {
            self.search = text;
            self.search_hit = None;
            self.search_step(false);
        }
    }

    /// Switches to the view a digit names, if this profile offers one there.
    fn select_view(&mut self, digit: char) {
        let number = digit.to_digit(10).unwrap_or(0) as usize;
        match self.profile.views().get(number.saturating_sub(1)) {
            Some(view) => self.view = *view,
            None => self.notice = Some(format!("no view {digit}")),
        }
    }

    /// Queues a handoff to monitor, or says why there cannot be one.
    fn request_handoff(&mut self, monitor: Monitor) {
        let path = std::env::var_os("PATH");
        match self.device.handoff(monitor, path.as_deref()) {
            Ok(program) => self.handoff = Some((monitor, program)),
            Err(reason) => self.notice = Some(reason),
        }
    }
}

fn has_ctrl(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
}
