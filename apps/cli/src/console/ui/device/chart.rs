//! A line chart of readings over time.

use std::time::Instant;

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::symbols::Marker;
use ratatui::widgets::{Axis, Chart, Dataset, GraphType};
use ratatui::Frame;

use crate::console::device::Run;
use crate::console::ui::format::{bytes, duration};
use crate::console::ui::theme::{pane, DIM};

/// The time every graph of one frame spans.
#[derive(Debug, Clone, Copy)]
pub(super) struct TimeRange {
    pub(super) now: Instant,
    pub(super) window_secs: f64,
}

/// One named reading drawn as a set of runs.
pub(super) struct Series {
    pub(super) name: &'static str,
    pub(super) color: Color,
    pub(super) runs: Vec<Run>,
}

/// Several readings on the same axes, from zero to ceiling.
pub(super) struct LineChart {
    pub(super) title: String,
    pub(super) series: Vec<Series>,
    pub(super) time: TimeRange,
    pub(super) ceiling: f64,
    /// The labels at zero, half and all of the ceiling.
    pub(super) labels: [String; 3],
}

impl LineChart {
    pub(super) fn draw(&self, frame: &mut Frame, area: Rect) {
        let window_secs = self.time.window_secs;
        let time_labels = [
            format!("-{}", duration(window_secs as u64)),
            "now".to_owned(),
        ];
        let axis = Axis::default().style(Style::default().fg(DIM));
        let chart = Chart::new(self.series.iter().flat_map(datasets).collect())
            .block(pane(&self.title, false))
            .x_axis(axis.clone().bounds([-window_secs, 0.0]).labels(time_labels))
            .y_axis(axis.bounds([0.0, self.ceiling]).labels(self.labels.clone()));
        frame.render_widget(chart, area);
    }
}

/// One line per run.
fn datasets(series: &Series) -> impl Iterator<Item = Dataset<'_>> {
    series.runs.iter().enumerate().map(|(index, run)| {
        let dataset = Dataset::default()
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(series.color))
            .data(run);
        // one reading can be several lines (cut where data was missing), but it should only show
        // up once in the legend.
        if index == 0 {
            dataset.name(series.name)
        } else {
            dataset
        }
    })
}

/// The largest value of every series, or at_least when all of them stay below it.
pub(super) fn largest_value(series: &[&[Run]], at_least: f64) -> f64 {
    series
        .iter()
        .flat_map(|runs| runs.iter().flatten())
        .map(|(_, value)| *value)
        .fold(at_least, f64::max)
}

/// Axis labels for plain numbers.
pub(super) fn number_labels(ceiling: f64) -> [String; 3] {
    [
        "0".to_owned(),
        format!("{:.0}", ceiling / 2.0),
        format!("{ceiling:.0}"),
    ]
}

/// Axis labels for bytes.
pub(super) fn byte_labels(ceiling: f64) -> [String; 3] {
    [
        "0".to_owned(),
        bytes((ceiling / 2.0) as u64),
        bytes(ceiling as u64),
    ]
}
