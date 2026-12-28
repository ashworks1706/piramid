//! The colours of the console, and the small pieces every view is built from.

use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

/// Focused borders, keys and graphs.
pub(in crate::console) const ACCENT: Color = Color::Cyan;
/// Text that explains, and everything that is off.
pub(in crate::console) const DIM: Color = Color::DarkGray;
/// Background of the selected row in a list.
const SELECTED_ROW: Color = Color::Rgb(40, 44, 52);

/// Columns of the list on the left side of a view.
pub(super) const SIDEBAR_WIDTH: u16 = 34;

/// A bordered box with a title.
pub(super) fn pane(title: &str, focused: bool) -> Block<'static> {
    let border_color = if focused { ACCENT } else { DIM };
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .title(title.to_owned().fg(Color::White).bold())
}

/// A message shown where the content of a pane would be.
pub(super) fn message(text: impl Into<String>, color: Color) -> Paragraph<'static> {
    Paragraph::new(text.into().fg(color))
}

/// The title of a group of fields.
pub(super) fn heading(text: &str) -> Line<'static> {
    format!("  {text}").fg(DIM).bold().into()
}

/// One name and its value, with the names padded to the same width.
pub(super) fn field(name: &str, value: &str) -> Line<'static> {
    const NAME_WIDTH: usize = 18;
    Line::from(vec![
        format!("  {name:<NAME_WIDTH$}").fg(DIM),
        Span::raw(value.to_owned()),
    ])
}

/// How a list shows the row the cursor is on.
pub(super) fn selected_row_style() -> Style {
    Style::default()
        .bg(SELECTED_ROW)
        .add_modifier(Modifier::BOLD)
}
