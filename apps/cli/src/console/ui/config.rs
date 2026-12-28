//! The config view: the configuration as the server resolved it.

use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::theme::{message, pane, ACCENT, DIM};
use crate::console::app::App;
use crate::console::types::ConfigState;

pub(super) fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let body = match &app.config {
        None => message("  not loaded", DIM),
        Some(ConfigState::Loading) => message("  reading the configuration from the server", DIM),
        Some(ConfigState::Failed(reason)) => message(format!("  {reason}"), Color::Red),
        Some(ConfigState::Loaded(yaml)) => {
            let rows = usize::from(area.height.saturating_sub(2)).max(1);
            let visible = yaml.lines().skip(app.config_scroll).take(rows);
            Paragraph::new(visible.map(yaml_line).collect::<Vec<_>>())
        }
    };
    frame.render_widget(body.block(pane(" config ", true)), area);
}

/// One line of YAML, with the name of a section in colour.
fn yaml_line(line: &str) -> Line<'static> {
    let content = line.trim_start();
    let indent = line.len() - content.len();
    let content = if line.trim_end().ends_with(':') {
        content.to_owned().fg(ACCENT)
    } else {
        Span::raw(content.to_owned())
    };
    Line::from(vec![Span::raw(" ".repeat(2 + indent)), content])
}
