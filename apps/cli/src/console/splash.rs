//! The splash screen: the logo animation, played once before the console draws.

use std::time::Duration;

use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Text};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::ui::theme::{ACCENT, DIM};
use crate::animation::CLI_FRAMES;

/// Time each frame is shown, the pace piramid serve plays the same frames at.
pub const FRAME: Duration = Duration::from_millis(45);

/// Time the finished logo is held before the console draws.
pub const HOLD: Duration = Duration::from_millis(600);

/// The line under the logo.
pub const TAGLINE: &str = "inference engine for RAG";

/// Rows the tagline takes, with the blank row above it.
const TAGLINE_ROWS: u16 = 2;

/// The animation frames, trimmed to the rows and columns any frame uses.
pub struct Splash {
    frames: Vec<Vec<String>>,
    width: u16,
    height: u16,
}

impl Default for Splash {
    fn default() -> Self {
        Self::new(CLI_FRAMES)
    }
}

impl Splash {
    /// A splash over the given frames, with blank rows and columns shared by every frame removed.
    pub fn new(frames: &[&str]) -> Self {
        let frames = trim(frames);
        let height = frames.first().map_or(0, Vec::len);
        let width = frames
            .iter()
            .flatten()
            .map(|row| row.chars().count())
            .max()
            .unwrap_or(0);
        Self {
            frames,
            width: u16::try_from(width).unwrap_or(u16::MAX),
            height: u16::try_from(height).unwrap_or(u16::MAX),
        }
    }

    /// How many frames play.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether there is nothing to play.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Columns and rows the logo takes, without the tagline.
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    /// Whether the logo and its tagline fit in the area.
    pub fn fits(&self, area: Rect) -> bool {
        !self.is_empty() && area.width >= self.width && area.height >= self.height + TAGLINE_ROWS
    }

    /// Draws one frame centred in the frame's area; the last frame carries the tagline.
    pub fn draw(&self, frame: &mut Frame, index: usize) {
        let Some(rows) = self.frames.get(index.min(self.len().saturating_sub(1))) else {
            return;
        };
        let [logo, _, tagline] = Layout::vertical([
            Constraint::Length(self.height),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .flex(Flex::Center)
        .areas(frame.area());
        let [logo] = Layout::horizontal([Constraint::Length(self.width)])
            .flex(Flex::Center)
            .areas(logo);
        let text = Text::from(
            rows.iter()
                .map(|row| Line::raw(row.as_str()))
                .collect::<Vec<_>>(),
        );
        frame.render_widget(Paragraph::new(text).style(Style::new().fg(ACCENT)), logo);
        let is_last = index + 1 >= self.len();
        if is_last {
            frame.render_widget(
                Paragraph::new(TAGLINE)
                    .style(Style::new().fg(DIM))
                    .centered(),
                tagline,
            );
        }
    }
}

// cut all frames by the same amount. if every frame were cut on its own, the logo would jump
// around while it plays.
/// Every frame split into rows, all the same height, cut to the rows and columns any frame uses.
pub fn trim(frames: &[&str]) -> Vec<Vec<String>> {
    let Some(bounds) = Bounds::around(frames) else {
        return frames.iter().map(|_| Vec::new()).collect();
    };
    frames.iter().map(|frame| bounds.cut(frame)).collect()
}

/// The rows and columns that hold the logo, first and last included.
struct Bounds {
    top: usize,
    bottom: usize,
    left: usize,
    right: usize,
}

impl Bounds {
    /// The smallest bounds around everything drawn in any frame. None when all of them are blank.
    fn around(frames: &[&str]) -> Option<Self> {
        let mut bounds: Option<Self> = None;
        for frame in frames {
            for (row, line) in frame.lines().enumerate() {
                for (column, _) in line.chars().enumerate().filter(|(_, cell)| *cell != ' ') {
                    bounds = Some(match bounds {
                        Some(bounds) => bounds.including(row, column),
                        None => Self {
                            top: row,
                            bottom: row,
                            left: column,
                            right: column,
                        },
                    });
                }
            }
        }
        bounds
    }

    fn including(self, row: usize, column: usize) -> Self {
        Self {
            top: self.top.min(row),
            bottom: self.bottom.max(row),
            left: self.left.min(column),
            right: self.right.max(column),
        }
    }

    /// The rows of one frame inside the bounds, blank where the frame has none.
    fn cut(&self, frame: &str) -> Vec<String> {
        let lines: Vec<&str> = frame.lines().collect();
        let width = self.right - self.left + 1;
        (self.top..=self.bottom)
            .map(|row| {
                let line = lines.get(row).copied().unwrap_or_default();
                let cells: String = line.chars().skip(self.left).take(width).collect();
                cells.trim_end().to_owned()
            })
            .collect()
    }
}
