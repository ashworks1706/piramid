//! The loaded model: how fast it generates, and its key/value cache and queue.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Stylize};
use ratatui::symbols::{block, shade};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::cells::kv_cells;
use super::chart::{largest_value, number_labels, LineChart, Series, TimeRange};
use crate::console::client::InferenceMetrics;
use crate::console::device::DeviceView;
use crate::console::ui::format::{percent, thousands_u64, unmeasured};
use crate::console::ui::theme::{pane, ACCENT, DIM};

/// Fewest rows of the chart, borders included.
const CHART_HEIGHT: u16 = 7;
/// Rows of the key/value cache panel, borders included.
const CACHE_HEIGHT: u16 = 6;
/// Width of the key/value cache panel beside the chart.
const CACHE_WIDTH: u16 = 52;
/// Views below this width stack the chart above the key/value cache panel.
const SIDE_BY_SIDE_WIDTH: u16 = 100;

/// Fewest rows the two panels need in a view that wide.
pub(super) fn min_height(view_width: u16) -> u16 {
    if view_width >= SIDE_BY_SIDE_WIDTH {
        CACHE_HEIGHT.max(CHART_HEIGHT)
    } else {
        CACHE_HEIGHT + CHART_HEIGHT
    }
}

/// Decode rate, time to first token, key/value cache and scheduler state.
pub(super) fn draw(
    frame: &mut Frame,
    view: &DeviceView,
    latest: &InferenceMetrics,
    time: TimeRange,
    area: Rect,
) {
    let [chart_area, cache_area] = if area.width >= SIDE_BY_SIDE_WIDTH {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(CACHE_WIDTH)]).areas(area)
    } else {
        Layout::vertical([
            Constraint::Min(CHART_HEIGHT),
            Constraint::Length(CACHE_HEIGHT),
        ])
        .areas(area)
    };
    draw_speed(frame, view, latest, time, chart_area);
    draw_cache(frame, latest, cache_area);
}

fn draw_speed(
    frame: &mut Frame,
    view: &DeviceView,
    latest: &InferenceMetrics,
    time: TimeRange,
    area: Rect,
) {
    let decode_rate = latest
        .decode_tokens_per_second
        .map_or_else(unmeasured, |rate| format!("{rate:.1} tok/s"));
    let first_token = latest
        .avg_time_to_first_token_ms
        .map_or_else(unmeasured, |latency_ms| format!("{latency_ms:.0} ms"));
    let decode_runs = view.inference_series(time.now, |inference| {
        inference.decode_tokens_per_second.map(f64::from)
    });
    let first_token_runs = view.inference_series(time.now, |inference| {
        inference.avg_time_to_first_token_ms.map(f64::from)
    });
    let ceiling = largest_value(&[&decode_runs, &first_token_runs], 1.0);
    LineChart {
        title: format!(" generation  decode {decode_rate}  first token {first_token} "),
        series: vec![
            Series {
                name: "decode tok/s",
                color: ACCENT,
                runs: decode_runs,
            },
            Series {
                name: "first token ms",
                color: Color::Yellow,
                runs: first_token_runs,
            },
        ],
        time,
        ceiling,
        labels: number_labels(ceiling),
    }
    .draw(frame, area);
}

fn draw_cache(frame: &mut Frame, latest: &InferenceMetrics, area: Rect) {
    let block = pane(&format!(" {} on {} ", latest.model, latest.device), false);
    let bar_width = usize::from(block.inner(area).width.saturating_sub(4));
    let free_blocks = latest
        .kv_blocks_total
        .saturating_sub(latest.kv_blocks_used)
        .saturating_sub(latest.kv_blocks_cached);
    let lines = vec![
        block_bar(latest, bar_width),
        counts_line(&[
            ("used", ACCENT, latest.kv_blocks_used),
            ("cached", Color::Magenta, latest.kv_blocks_cached),
            ("free", DIM, free_blocks),
            ("of", DIM, latest.kv_blocks_total),
        ]),
        Line::from(vec![
            "  prefix hits ".fg(DIM),
            Span::raw(percent(latest.prefix_hit_rate.map(|rate| rate * 100.0))),
            "  evictions ".fg(DIM),
            Span::raw(thousands_u64(latest.kv_evictions)),
        ]),
        counts_line(&[
            ("queue", DIM, latest.queue_depth),
            ("running", DIM, latest.running),
            ("batch", DIM, latest.last_batch_size),
            ("preempted", DIM, latest.preemptions),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The blocks of the key/value cache as one bar: used, cached, free.
fn block_bar(latest: &InferenceMetrics, width: usize) -> Line<'static> {
    let [used_cells, cached_cells, free_cells] = kv_cells(
        latest.kv_blocks_used,
        latest.kv_blocks_cached,
        latest.kv_blocks_total,
        width,
    );
    Line::from(vec![
        Span::raw("  "),
        block::FULL.repeat(used_cells).fg(ACCENT),
        block::FULL.repeat(cached_cells).fg(Color::Magenta),
        shade::LIGHT.repeat(free_cells).fg(DIM),
    ])
}

/// Named counts on one line.
fn counts_line(counts: &[(&str, Color, u64)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (name, color, count) in counts {
        spans.push(format!("  {name} ").fg(*color));
        spans.push(Span::raw(thousands_u64(*count)));
    }
    Line::from(spans)
}
