//! Moving in the units view: the selection in the list, or the lines of the log pane.

use super::App;
use crate::console::types::Focus;

impl App {
    pub(super) fn move_down(&mut self, steps: usize) {
        match self.focus {
            Focus::Units => self.select(self.selected + steps),
            Focus::Logs => {
                let rows = self.log_rows;
                let state = self.current_mut();
                let last_top = state.logs.len().saturating_sub(rows);
                state.scroll = (state.scroll + steps).min(last_top);
                // scrolled down to the end? then stick to the end again, like tail -f. go up and
                // it stops moving, so you can read.
                state.follow = state.scroll >= last_top;
            }
        }
    }

    pub(super) fn move_up(&mut self, steps: usize) {
        match self.focus {
            Focus::Units => self.select(self.selected.saturating_sub(steps)),
            Focus::Logs => {
                let rows = self.log_rows;
                let state = self.current_mut();
                if state.follow {
                    state.scroll = state.logs.len().saturating_sub(rows);
                }
                state.scroll = state.scroll.saturating_sub(steps);
                state.follow = false;
            }
        }
    }

    pub(super) fn move_to_top(&mut self) {
        match self.focus {
            Focus::Units => self.select(0),
            Focus::Logs => {
                let state = self.current_mut();
                state.scroll = 0;
                state.follow = false;
            }
        }
    }

    pub(super) fn move_to_bottom(&mut self) {
        match self.focus {
            Focus::Units => self.select(usize::MAX),
            Focus::Logs => self.current_mut().follow = true,
        }
    }

    pub(super) fn cycle_focus(&mut self) {
        self.focus = match self.focus {
            Focus::Units => Focus::Logs,
            Focus::Logs => Focus::Units,
        };
    }

    /// Goes to the next line that contains the search, wrapping around at the end.
    pub(super) fn search_step(&mut self, backwards: bool) {
        if self.search.is_empty() {
            self.notice = Some("no search; press / first".into());
            return;
        }
        let state = self.current();
        // first search? then start at the end that makes the first step land on the other end.
        let first_start = if backwards {
            0
        } else {
            state.logs.len().saturating_sub(1)
        };
        let start = self.search_hit.unwrap_or(first_start);
        let Some(hit) = state.logs.find(&self.search, start, backwards) else {
            self.notice = Some(format!("no match for {:?}", self.search));
            return;
        };

        let half_page = self.log_rows / 2;
        let state = self.current_mut();
        state.follow = false;
        state.scroll = hit.saturating_sub(half_page);
        self.search_hit = Some(hit);
        self.focus = Focus::Logs;
    }

    /// Moves the selection, at most to the last unit. A search belongs to one unit, so its
    /// position is dropped.
    fn select(&mut self, index: usize) {
        self.selected = index.min(self.units.len().saturating_sub(1));
        self.search_hit = None;
    }
}
