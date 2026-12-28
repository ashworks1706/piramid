//! Where every panel of the device view goes.

use std::time::Instant;

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Stylize};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::chart::TimeRange;
use super::{budget, generation, gpu, machine};
use crate::console::app::App;
use crate::console::device::DeviceView;
use crate::console::ui::theme::{pane, DIM};

/// Fewest seconds the graphs span, for a console that was just started.
const MIN_WINDOW_SECS: f64 = 60.0;

/// Host, GPU and generation stats of the watched server, graphed over the refresh history.
pub(in crate::console::ui) fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let view = &app.device;
    let budget = view.latest_budget();
    let inference = view.latest_inference();
    // no model or no gpu -> no panel, and the graphs above get the space.
    let budget_height = budget.map_or(0, |_| budget::HEIGHT);
    let generation_height = match inference {
        Some(_) => Constraint::Min(generation::min_height(area.width)),
        None => Constraint::Length(0),
    };
    let [about_area, compute_row, memory_row, budget_area, generation_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(6),
        Constraint::Min(6),
        Constraint::Length(budget_height),
        generation_height,
    ])
    .areas(area);

    draw_about(frame, app, about_area);
    let time = time_range(view);
    draw_machine_graphs(frame, view, time, compute_row, memory_row);
    if let Some(budget) = budget {
        budget::draw(frame, budget, budget_area);
    }
    if let Some(inference) = inference {
        generation::draw(frame, view, inference, time, generation_area);
    }
}

/// From the oldest refresh to now.
fn time_range(view: &DeviceView) -> TimeRange {
    let now = Instant::now();
    let history_secs = view.samples.front().map_or(0.0, |oldest| {
        now.saturating_duration_since(oldest.at).as_secs_f64()
    });
    TimeRange {
        now,
        window_secs: history_secs.max(MIN_WINDOW_SECS),
    }
}

/// Says whose numbers these are.
fn draw_about(frame: &mut Frame, app: &App, area: Rect) {
    let (whose, color, hint) = if app.device.local() {
        (
            "  this machine  ",
            Color::Green,
            "h hands the terminal to htop, n to nvtop, quitting either returns here",
        )
    } else {
        (
            "  remote server  ",
            Color::Yellow,
            "htop and nvtop would show this machine, not the server, so h and n are off",
        )
    };
    let line = Line::from(vec![whose.fg(color), hint.fg(DIM)]);
    let title = format!(" device {} ", app.base_url());
    frame.render_widget(Paragraph::new(line).block(pane(&title, true)), area);
}

// the host is column 1, and every gpu gets its own column next to it. compute on top, memory
// below.
fn draw_machine_graphs(
    frame: &mut Frame,
    view: &DeviceView,
    time: TimeRange,
    compute_row: Rect,
    memory_row: Rect,
) {
    let gpu_indices = view.gpu_indices();
    let columns = Layout::horizontal(vec![Constraint::Fill(1); gpu_indices.len() + 1]);
    let compute_cells = columns.split(compute_row);
    let memory_cells = columns.split(memory_row);
    let mut cells = compute_cells.iter().zip(memory_cells.iter());

    if let Some((compute_area, memory_area)) = cells.next() {
        machine::draw_cpu(frame, view, time, *compute_area);
        machine::draw_memory(frame, view, time, *memory_area);
    }
    for (index, (compute_area, memory_area)) in gpu_indices.into_iter().zip(cells) {
        gpu::draw_compute(frame, view, index, time, *compute_area);
        gpu::draw_memory(frame, view, index, time, *memory_area);
    }
}
