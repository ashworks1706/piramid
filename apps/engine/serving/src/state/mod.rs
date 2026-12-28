//! Process-wide shared state of the server.

mod app_state;
mod collections;
mod reload;
mod write_access;

pub use app_state::{AppState, SharedState};
