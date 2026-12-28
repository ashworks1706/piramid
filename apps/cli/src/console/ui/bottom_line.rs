//! The line at the bottom: a question, the text being typed, or key hints.

use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::Frame;

use super::key_tables::{hints, SHARED_HINTS};
use super::theme::{ACCENT, DIM};
use crate::console::app::App;
use crate::console::types::{Mode, Profile};

pub(super) fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let line = match (&app.collections.pending, app.mode) {
        (Some(pending), _) => question_line(&pending.question()),
        (None, Mode::Command) => typing_line(":", &app.input, ACCENT),
        (None, Mode::Search) => typing_line("/", &app.input, Color::Yellow),
        (None, Mode::Normal) => hint_line(app),
    };
    frame.render_widget(line, area);
}

fn question_line(question: &str) -> Line<'static> {
    Line::from(vec![
        " confirm ".fg(Color::Black).bg(Color::Yellow),
        format!(" {question}").fg(Color::Yellow),
    ])
}

fn typing_line(prompt: &'static str, input: &str, color: Color) -> Line<'static> {
    Line::from(vec![
        prompt.fg(color),
        Span::raw(input.to_owned()),
        "█".fg(color),
    ])
}

fn hint_line(app: &App) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, action) in hints(app.view).iter().chain(SHARED_HINTS) {
        spans.push(format!(" {key}").fg(ACCENT).bold());
        spans.push(format!(" {action}").fg(DIM));
    }
    let watching = match app.profile {
        Profile::Developer => format!("   {} · {}", app.base_url(), app.web_url()),
        Profile::Production => format!("   {}", app.base_url()),
    };
    spans.push(watching.fg(DIM));
    Line::from(spans)
}
