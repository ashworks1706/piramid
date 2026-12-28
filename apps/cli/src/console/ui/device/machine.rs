//! Processor and memory of the host, with the share of the server process in it.

use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::Frame;

use super::chart::{byte_labels, LineChart, Series, TimeRange};
use crate::console::client::HostMetrics;
use crate::console::device::{DeviceView, Run};
use crate::console::ui::format::{optional_bytes, percent};
use crate::console::ui::theme::ACCENT;

pub(super) fn draw_cpu(frame: &mut Frame, view: &DeviceView, time: TimeRange, area: Rect) {
    let latest = view.latest();
    let title = format!(
        " cpu  host {}  piramid {} ",
        percent(latest.and_then(|host| host.cpu_percent)),
        percent(latest.and_then(|host| host.process_cpu_percent))
    );
    let host = view.series(time.now, |host| host.cpu_percent.map(f64::from));
    let process = view.series(time.now, |host| host.process_cpu_percent.map(f64::from));
    LineChart {
        title,
        series: host_and_process(host, process),
        time,
        ceiling: 100.0,
        labels: ["0%".to_owned(), "50%".to_owned(), "100%".to_owned()],
    }
    .draw(frame, area);
}

pub(super) fn draw_memory(frame: &mut Frame, view: &DeviceView, time: TimeRange, area: Rect) {
    let latest = view.latest();
    let title = format!(
        " memory  host {} of {}  piramid {} ",
        optional_bytes(latest.and_then(|host| host.memory_used_bytes)),
        optional_bytes(latest.and_then(|host| host.memory_total_bytes)),
        optional_bytes(latest.and_then(|host| host.process_resident_bytes))
    );
    let used = view.series(time.now, |host| {
        host.memory_used_bytes.map(|bytes| bytes as f64)
    });
    let resident = view.series(time.now, |host| {
        host.process_resident_bytes.map(|bytes| bytes as f64)
    });
    let ceiling = memory_ceiling(
        view.samples
            .iter()
            .filter_map(|sample| sample.host.as_ref()),
    );
    LineChart {
        title,
        series: host_and_process(used, resident),
        time,
        ceiling,
        labels: byte_labels(ceiling),
    }
    .draw(frame, area);
}

fn host_and_process(host: Vec<Run>, process: Vec<Run>) -> Vec<Series> {
    vec![
        Series {
            name: "host",
            color: ACCENT,
            runs: host,
        },
        Series {
            name: "piramid",
            color: Color::Magenta,
            runs: process,
        },
    ]
}

/// The top of the memory axis: the largest total the server reported, else the largest reading.
fn memory_ceiling<'a>(readings: impl Iterator<Item = &'a HostMetrics>) -> f64 {
    let largest_bytes = readings
        .filter_map(|host| {
            host.memory_total_bytes
                .or(host.memory_used_bytes)
                .or(host.process_resident_bytes)
        })
        .max()
        .unwrap_or(0);
    // never 0, or the axis would have no height.
    (largest_bytes as f64).max(1.0)
}
