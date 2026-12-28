//! The units view: the list of units, and the logs of the selected one.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::Frame;

use super::format::truncate;
use super::theme::{message, pane, selected_row_style, ACCENT, DIM, SIDEBAR_WIDTH};
use crate::console::app::{App, UnitState};
use crate::console::types::{Focus, Group, LogLine, Status, Stream};

/// The units, under the heading of the group each belongs to.
pub(super) fn draw_sidebar(frame: &mut Frame, app: &App, area: Rect) {
    let mut items: Vec<ListItem> = Vec::new();
    let mut selected_row = 0;
    for group in Group::ALL {
        let members: Vec<(usize, &UnitState)> = app
            .units
            .iter()
            .enumerate()
            .filter(|(_, state)| state.unit.group == group)
            .collect();
        if members.is_empty() {
            continue;
        }
        items.push(ListItem::new(format!(" {}", group.title()).fg(DIM).bold()));
        for (index, state) in members {
            // the headings are rows of the list too, so the row of a unit is not its index.
            if index == app.selected {
                selected_row = items.len();
            }
            items.push(unit_row(state));
        }
    }

    let list = List::new(items)
        .block(pane(" units ", app.focus == Focus::Units))
        .highlight_style(selected_row_style());
    let mut state = ListState::default().with_selected(Some(selected_row));
    frame.render_stateful_widget(list, area, &mut state);
}

fn unit_row(state: &UnitState) -> ListItem<'static> {
    let port = port_label(state.unit.url.as_deref());
    let name_width = usize::from(SIDEBAR_WIDTH).saturating_sub(6 + port.len());
    let name = truncate(&state.unit.id, name_width);
    ListItem::new(Line::from(vec![
        format!("  {} ", state.status.glyph()).fg(status_color(&state.status)),
        Span::raw(format!("{name:<name_width$}")),
        port.fg(DIM),
    ]))
}

/// The port of a URL as :3000, or nothing when the URL has none.
fn port_label(url: Option<&str>) -> String {
    url.and_then(|url| url.rsplit(':').next())
        .filter(|port| port.chars().all(|character| character.is_ascii_digit()))
        .map(|port| format!(":{port}"))
        .unwrap_or_default()
}

fn status_color(status: &Status) -> Color {
    match status {
        Status::Stopped => DIM,
        Status::Starting => Color::Yellow,
        Status::Running => Color::Green,
        Status::Exited(0) => Color::Blue,
        Status::Exited(_) | Status::Failed(_) => Color::Red,
    }
}

/// The captured output of the selected unit.
pub(super) fn draw_logs(frame: &mut Frame, app: &mut App, area: Rect) {
    let rows = usize::from(area.height.saturating_sub(2)).max(1);
    // only here do we know how high the pane really is. the keys need it later to scroll half a
    // page.
    app.log_rows = rows;

    let state = app.current();
    let hint = format!(" {} ", state.unit.hint).fg(DIM);
    let block = pane(&logs_title(state), app.focus == Focus::Logs)
        .title_bottom(Line::from(hint).right_aligned());
    let body = if state.logs.is_empty() {
        message("  nothing captured yet — press enter to start", DIM)
    } else {
        Paragraph::new(visible_lines(app, state, rows))
    };
    frame.render_widget(body.block(block), area);
}

fn logs_title(state: &UnitState) -> String {
    let elapsed = state
        .started_at
        .filter(|_| state.status.is_active())
        .map(|started_at| format!(" · {}s", started_at.elapsed().as_secs()))
        .unwrap_or_default();
    let follow = if state.follow { " · follow" } else { "" };
    format!(
        " {} · {}{elapsed} · {} lines{follow} ",
        state.unit.id,
        state.status.label(),
        state.logs.len(),
    )
}

fn visible_lines(app: &App, state: &UnitState, rows: usize) -> Vec<Line<'static>> {
    let last_top = state.logs.len().saturating_sub(rows);
    let top = if state.follow {
        last_top
    } else {
        state.scroll.min(last_top)
    };
    let search = app.search.to_lowercase();
    state
        .logs
        .lines()
        .enumerate()
        // only build the lines you can see. the buffer has thousands, and we draw many times per
        // second.
        .skip(top)
        .take(rows)
        .map(|(index, line)| {
            let is_match = !search.is_empty() && line.text.to_lowercase().contains(&search);
            let is_current_match = is_match && app.search_hit == Some(index);
            log_line(line, is_match, is_current_match)
        })
        .collect()
}

fn log_line(line: &LogLine, is_match: bool, is_current_match: bool) -> Line<'static> {
    let mut style = match line.stream {
        Stream::Out => Style::default(),
        Stream::Err => Style::default().fg(Color::Gray),
        Stream::Meta => Style::default().fg(ACCENT).italic(),
    };
    if is_match {
        style = style.fg(Color::Yellow);
    }
    if is_current_match {
        style = style.add_modifier(Modifier::BOLD | Modifier::REVERSED);
    }
    Line::from(vec![
        line.at.format("%H:%M:%S ").to_string().fg(DIM),
        Span::styled(line.text.clone(), style),
    ])
}
