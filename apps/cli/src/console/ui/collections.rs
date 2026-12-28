//! The collections view: every collection, and the numbers of the selected one.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Sparkline, Wrap};
use ratatui::Frame;

use super::format::{bytes, duration, micros, millis, thousands, truncate, unmeasured};
use super::theme::{field, heading, message, pane, selected_row_style, ACCENT, DIM, SIDEBAR_WIDTH};
use crate::console::app::App;
use crate::console::client::{ClientError, CollectionMetrics, WalStats};
use crate::console::collections::Row;

/// The collection list beside the detail of the selected one.
pub(super) fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let [list, right] =
        Layout::horizontal([Constraint::Length(SIDEBAR_WIDTH), Constraint::Min(24)]).areas(area);
    let [detail, latency] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(9)]).areas(right);

    if app.collections.rows.is_empty() {
        draw_empty_list(frame, app, list);
    } else {
        draw_list(frame, app, list);
    }
    draw_detail(frame, app, detail);
    draw_latency(frame, app, latency);
}

fn list_title(app: &App) -> String {
    format!(" collections {} ", app.collections.rows.len())
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect) {
    let width = usize::from(area.width.saturating_sub(4)).max(12);
    let items = app
        .collections
        .rows
        .iter()
        .map(|row| collection_row(row, width));
    let list = List::new(items)
        .block(pane(&list_title(app), true))
        .highlight_style(selected_row_style());
    let mut state = ListState::default().with_selected(Some(app.collections.selected));
    frame.render_stateful_widget(list, area, &mut state);
}

fn collection_row(row: &Row, width: usize) -> ListItem<'static> {
    let count = row.vectors().map_or_else(|| "-".to_owned(), thousands);
    let name_width = width.saturating_sub(count.len() + 3);
    let name = truncate(&row.name, name_width);
    let (glyph, color) = if row.problem().is_some() {
        ("!", Color::Red)
    } else if row.loaded() {
        ("*", Color::Green)
    } else {
        ("o", DIM)
    };
    ListItem::new(Line::from(vec![
        format!(" {glyph} ").fg(color),
        Span::raw(format!("{name:<name_width$}")),
        count.fg(DIM),
    ]))
}

/// Says why there is no collection to list.
fn draw_empty_list(frame: &mut Frame, app: &App, area: Rect) {
    let has_answered = app.collections.snapshot.is_some();
    let lines: Vec<Line> = match &app.collections.error {
        Some(ClientError::Unreachable(..)) => vec![
            "  no server at".fg(Color::Red).into(),
            format!("  {}", app.base_url()).fg(Color::Red).into(),
            Line::default(),
            "  Start one with piramid".fg(DIM).into(),
            "  serve, or set console.".fg(DIM).into(),
            "  base_url to watch another.".fg(DIM).into(),
        ],
        Some(error) => vec![format!("  {error}").fg(Color::Red).into()],
        None if has_answered => vec!["  no collections yet".fg(DIM).into()],
        None => vec!["  connecting".fg(DIM).into()],
    };
    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(pane(&list_title(app), true));
    frame.render_widget(paragraph, area);
}

fn draw_detail(frame: &mut Frame, app: &App, area: Rect) {
    let Some(row) = app.collections.current() else {
        let hint = if app.collections.error.is_some() {
            "  nothing to show until a server answers"
        } else {
            "  select a collection"
        };
        frame.render_widget(message(hint, DIM).block(pane(" collection ", true)), area);
        return;
    };
    let title = match row.vectors() {
        Some(count) => format!(" {} {} documents ", row.name, thousands(count)),
        None => format!(" {} not open ", row.name),
    };
    let detail = Paragraph::new(detail_lines(row)).block(pane(&title, true));
    frame.render_widget(detail, area);
}

fn detail_lines(row: &Row) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(problem) = row.problem() {
        lines.push(format!("  {problem}").fg(Color::Red).bold().into());
        lines.push(Line::default());
    }
    let Some(metrics) = &row.metrics else {
        lines.push(
            "  on disk, not open. The server loads a collection on first use."
                .fg(DIM)
                .into(),
        );
        return lines;
    };
    lines.extend(collection_lines(row, metrics));
    lines.push(Line::default());
    lines.extend(latency_lines(metrics));
    lines.push(Line::default());
    lines.extend(durability_lines(row.wal.as_ref()));
    lines
}

fn collection_lines(row: &Row, metrics: &CollectionMetrics) -> [Line<'static>; 4] {
    let dimension = match (row.dimension(), &row.info) {
        (Some(dimension), _) => thousands(dimension),
        (None, Some(_)) => "none, no vector stored yet".to_owned(),
        (None, None) => unmeasured(),
    };
    let metric = row.metric().map_or_else(unmeasured, str::to_owned);
    [
        heading("collection"),
        field("dimension", &dimension),
        field("metric", &metric),
        field("memory", &bytes(metrics.memory_usage_bytes as u64)),
    ]
}

fn latency_lines(metrics: &CollectionMetrics) -> [Line<'static>; 5] {
    [
        heading("latency"),
        field("search", &millis(metrics.search_latency_ms)),
        field("insert", &millis(metrics.insert_latency_ms)),
        field("lock read", &millis(metrics.lock_read_ms)),
        field("lock write", &millis(metrics.lock_write_ms)),
    ]
}

fn durability_lines(wal: Option<&WalStats>) -> [Line<'static>; 3] {
    let last_checkpoint = wal.and_then(|wal| wal.checkpoint_age_secs).map_or_else(
        || "never".to_owned(),
        |age_secs| format!("{} ago", duration(age_secs)),
    );
    let wal_size = wal
        .and_then(|wal| wal.wal_size_bytes)
        .map_or_else(|| "none".to_owned(), bytes);
    [
        heading("durability"),
        field("last checkpoint", &last_checkpoint),
        field("wal size", &wal_size),
    ]
}

/// The search latency of the selected collection over the refresh history.
fn draw_latency(frame: &mut Frame, app: &App, area: Rect) {
    let view = &app.collections;
    let history: Vec<u64> = view
        .current()
        .and_then(|row| view.history.get(&row.name))
        .map(|history| history.iter().copied().collect())
        .unwrap_or_default();
    let Some(peak) = history.iter().copied().max() else {
        let note = message("  no search has been measured yet", DIM);
        frame.render_widget(note.block(pane(" search latency ", false)), area);
        return;
    };

    let width = usize::from(area.width.saturating_sub(2)).max(1);
    let visible = &history[history.len().saturating_sub(width)..];
    let title = format!(" search latency peak {} ", micros(peak));
    let sparkline = Sparkline::default()
        .block(pane(&title, false))
        .data(visible)
        .style(Style::default().fg(ACCENT));
    frame.render_widget(sparkline, area);
}
