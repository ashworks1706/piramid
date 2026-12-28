//! The line at the top: mode, views, probes, and what went wrong.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::Frame;

use super::format::truncate;
use super::theme::{ACCENT, DIM};
use crate::console::app::App;
use crate::console::types::{Mode, Probe, Profile};

/// Characters of a probe failure that fit on the bar.
const PROBLEM_WIDTH: usize = 80;

pub(super) fn draw(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![
        " piramid ".fg(Color::Black).bg(ACCENT).bold(),
        mode_label(app.mode).fg(Color::Black).bg(Color::White),
    ];
    spans.extend(view_tabs(app));
    if !app.collections.version.is_empty() {
        spans.push(format!(" {} ", app.collections.version).fg(DIM));
    }
    spans.push(probe_light("server", &app.health.live));
    spans.push(probe_light("ready", &app.health.ready));
    if app.profile == Profile::Developer {
        spans.push(probe_light("web", &app.health.web));
    }
    spans.extend(messages(app));
    frame.render_widget(Line::from(spans), area);
}

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => " NORMAL ",
        Mode::Command => " COMMAND ",
        Mode::Search => " SEARCH ",
    }
}

/// The views of the profile, numbered with the key that opens each.
fn view_tabs(app: &App) -> Vec<Span<'static>> {
    let views = app.profile.views().iter().enumerate();
    views
        .map(|(index, view)| {
            let style = if *view == app.view {
                Style::default().fg(Color::Black).bg(Color::White).bold()
            } else {
                Style::default().fg(DIM)
            };
            Span::styled(format!(" {} {} ", index + 1, view.title()), style)
        })
        .collect()
}

/// The name of a probe with a light that says how it went.
fn probe_light(name: &str, probe: &Probe) -> Span<'static> {
    let (glyph, color) = match probe {
        Probe::Unknown => ("·", DIM),
        Probe::Up => ("●", Color::Green),
        Probe::Degraded(_) => ("◐", Color::Yellow),
        Probe::Down(_) => ("○", Color::Red),
    };
    format!(" {glyph} {name}").fg(color)
}

/// The notice of the console, then everything that went wrong.
fn messages(app: &App) -> Vec<Span<'static>> {
    let mut messages = Vec::new();
    if let Some(notice) = &app.notice {
        messages.push(format!("  {notice}").fg(Color::Magenta));
    }
    messages.extend(probe_problems(app));
    if let Some(reason) = &app.probes_stopped {
        messages.push(format!("  {reason}").fg(Color::Red));
    }
    if let Some(error) = &app.collections.error {
        messages.push(format!("  {error}").fg(Color::Red));
    }
    messages
}

// server down? then "not ready" is no news, so only say the first one.
/// Why each failing probe failed.
fn probe_problems(app: &App) -> Vec<Span<'static>> {
    let live = probe_problem("server", &app.health.live);
    let mut problems = vec![live.or_else(|| probe_problem("ready", &app.health.ready))];
    if app.profile == Profile::Developer {
        problems.push(probe_problem("web", &app.health.web));
    }
    problems.into_iter().flatten().collect()
}

fn probe_problem(name: &str, probe: &Probe) -> Option<Span<'static>> {
    let (reason, color) = match probe {
        Probe::Degraded(reason) => (reason, Color::Yellow),
        Probe::Down(reason) => (reason, Color::Red),
        Probe::Unknown | Probe::Up => return None,
    };
    Some(format!("  {name}: {}", truncate(reason, PROBLEM_WIDTH)).fg(color))
}
