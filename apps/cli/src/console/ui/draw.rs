//! The layout of the whole screen.

use ratatui::layout::{Constraint, Layout};
use ratatui::Frame;

use super::theme::SIDEBAR_WIDTH;
use super::{bottom_line, collections, config, device, help, status_bar, units};
use crate::console::app::App;
use crate::console::types::View;

/// Renders one frame.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let [bar, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    status_bar::draw(frame, app, bar);
    match app.view {
        View::Units => {
            let [sidebar, logs] =
                Layout::horizontal([Constraint::Length(SIDEBAR_WIDTH), Constraint::Min(20)])
                    .areas(body);
            units::draw_sidebar(frame, app, sidebar);
            units::draw_logs(frame, app, logs);
        }
        View::Collections => collections::draw(frame, app, body),
        View::Config => config::draw(frame, app, body),
        View::Device => device::draw(frame, app, body),
    }
    bottom_line::draw(frame, app, bottom);
    if app.help {
        help::draw(frame, app, frame.area());
    }
}
