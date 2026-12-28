//! The help overlay.

use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::key_tables::{help, SHARED_HELP};
use super::theme::{pane, ACCENT, DIM};
use crate::console::app::App;
use crate::console::types::Profile;

/// Columns the overlay takes when the terminal has them.
const WIDTH: u16 = 88;

/// Draws the overlay in the middle of area.
pub(super) fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let lines = help_lines(app);
    let width = WIDTH.min(area.width.saturating_sub(4));
    let height = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    // without this the view behind it would shine through the empty cells.
    frame.render_widget(Clear, popup);
    frame.render_widget(Paragraph::new(lines).block(pane(" help ", true)), popup);
}

fn help_lines(app: &App) -> Vec<Line<'static>> {
    let mut lines = vec![
        format!("{} view", app.view.title())
            .fg(ACCENT)
            .bold()
            .into(),
        Line::default(),
    ];
    for (key, action) in help(app.view).iter().chain(SHARED_HELP) {
        lines.push(Line::from(vec![
            format!("  {key:<24}").fg(Color::Yellow),
            Span::raw(*action),
        ]));
    }
    lines.push(Line::default());
    lines.push(profile_note(app.profile).fg(DIM).into());
    lines.push(Line::default());
    lines.push("any key closes this".fg(DIM).into());
    lines
}

fn profile_note(profile: Profile) -> &'static str {
    match profile {
        Profile::Developer => "  Running inside a checkout, so the units view can drive the repo.",
        Profile::Production => {
            "  Running outside a checkout. The units view needs a justfile and is hidden."
        }
    }
}
