//! The device memory budget, one bar per pool.

use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::symbols::{block, shade};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::cells::stacked_cells;
use crate::console::client::{GpuBudget, GpuPool};
use crate::console::ui::format::bytes;
use crate::console::ui::theme::{pane, ACCENT, DIM};

/// Rows of the panel, borders included.
pub(super) const HEIGHT: u16 = 5;

/// Width the pool names are padded to.
const POOL_NAME_WIDTH: usize = 8;

/// Colours of the pools, in the order the server sends them.
const POOL_COLORS: [Color; 3] = [ACCENT, Color::Magenta, Color::Yellow];

/// The device memory budget of the newest refresh.
pub(super) fn draw(frame: &mut Frame, budget: &GpuBudget, area: Rect) {
    let used_bytes = budget
        .pools
        .iter()
        .fold(0u64, |sum, pool| sum.saturating_add(pool.used_bytes));
    let mode = if budget.shared { "shared" } else { "split" };
    let title = format!(
        " device memory  {mode}  {} of {} ",
        bytes(used_bytes),
        bytes(budget.usable_bytes)
    );
    let block = pane(&title, false);
    let width = usize::from(block.inner(area).width);

    let lines = if budget.shared {
        shared_lines(budget, used_bytes, width)
    } else {
        let pools = budget.pools.iter().enumerate();
        pools
            .map(|(index, pool)| pool_line(pool, pool_color(index), width))
            .collect()
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// One bar for the whole budget, with the pools next to each other in it.
fn shared_lines(budget: &GpuBudget, used_bytes: u64, width: usize) -> Vec<Line<'static>> {
    let pool_bytes: Vec<u64> = budget.pools.iter().map(|pool| pool.used_bytes).collect();
    let mut cells = stacked_cells(&pool_bytes, budget.usable_bytes, width.saturating_sub(4));
    let free_cells = cells.pop().unwrap_or(0);

    let mut bar = vec![Span::raw("  ")];
    let mut legend = Vec::new();
    for (index, (pool, pool_cells)) in budget.pools.iter().zip(cells).enumerate() {
        let color = pool_color(index);
        bar.push(block::FULL.repeat(pool_cells).fg(color));
        legend.push(format!("  {} ", pool_name(pool)).fg(color));
        legend.push(Span::raw(bytes(pool.used_bytes)));
    }
    bar.push(shade::LIGHT.repeat(free_cells).fg(DIM));

    let free_bytes = budget.usable_bytes.saturating_sub(used_bytes);
    let free = vec![
        "  free ".fg(DIM),
        Span::raw(bytes(free_bytes)),
        "  every pool draws from one budget".fg(DIM),
    ];
    vec![Line::from(bar), Line::from(legend), Line::from(free)]
}

/// The bar of one pool against its own capacity.
fn pool_line(pool: &GpuPool, color: Color, width: usize) -> Line<'static> {
    let figures = format!(
        "  {} of {}",
        bytes(pool.used_bytes),
        bytes(pool.capacity_bytes)
    );
    // what is left for the bar: two spaces, the name, one space, the figures, two spaces.
    let bar_width = width.saturating_sub(2 + POOL_NAME_WIDTH + 1 + figures.len() + 2);
    let cells = stacked_cells(&[pool.used_bytes], pool.capacity_bytes, bar_width);
    let used_cells = cells.first().copied().unwrap_or(0);
    let free_cells = bar_width - used_cells;
    Line::from(vec![
        format!("  {:<POOL_NAME_WIDTH$} ", pool_name(pool)).fg(color),
        block::FULL.repeat(used_cells).fg(color),
        shade::LIGHT.repeat(free_cells).fg(DIM),
        Span::raw(figures),
    ])
}

/// The name of a pool as the console shows it.
fn pool_name(pool: &GpuPool) -> String {
    pool.pool.replace('_', " ")
}

fn pool_color(index: usize) -> Color {
    POOL_COLORS.get(index).copied().unwrap_or(DIM)
}
