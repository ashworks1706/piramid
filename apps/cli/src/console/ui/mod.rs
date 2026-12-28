//! Draws the console: status bar, unit list, log pane, command line, help.

// ratatui draws like a game: we dont change single parts of the screen, we say every time how the
// whole thing should look. it compares with the last frame and only sends the difference to the
// terminal.
//
// nothing in here changes what the app does, it only looks at the state (one small exception: the
// height of the log pane, see draw_logs() in units.rs).

mod bottom_line;
mod collections;
mod config;
mod device;
mod draw;
mod format;
mod help;
mod key_tables;
mod status_bar;
pub(super) mod theme;
mod units;

pub use device::{kv_cells, stacked_cells};
pub use draw::draw;
pub use format::{bytes, duration, micros, millis, thousands, thousands_u64};
