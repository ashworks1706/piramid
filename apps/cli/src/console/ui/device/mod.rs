//! The device view: the machine, its GPUs and the loaded model, graphed over the refresh history.

mod budget;
mod cells;
mod chart;
mod generation;
mod gpu;
mod machine;
mod view;

pub use cells::{kv_cells, stacked_cells};
pub(super) use view::draw;
