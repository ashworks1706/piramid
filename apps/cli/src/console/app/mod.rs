//! Console state and the key map. Drawing is in ui; processes are in runner.

// the brain of the console. it only changes state and never draws and never waits: event in,
// state changes, done. thats why you can test it without a terminal.

mod command;
mod control;
mod events;
mod keys;
mod scroll;
mod state;

pub use command::parse_command;
pub use state::{App, UnitState};
