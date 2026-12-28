//! Utilisation, temperature and memory of one GPU.

use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::Frame;

use super::chart::{byte_labels, largest_value, number_labels, LineChart, Series, TimeRange};
use crate::console::device::DeviceView;
use crate::console::ui::format::{celsius, optional_bytes, percent};
use crate::console::ui::theme::ACCENT;

pub(super) fn draw_compute(
    frame: &mut Frame,
    view: &DeviceView,
    index: u32,
    time: TimeRange,
    area: Rect,
) {
    let latest = view.latest_gpu(index);
    let title = format!(
        " {}  busy {}  temperature {} ",
        label(view, index),
        percent(latest.and_then(|gpu| gpu.utilization_percent)),
        celsius(latest.and_then(|gpu| gpu.temperature_celsius))
    );
    let busy = view.gpu_series(time.now, index, |gpu| {
        gpu.utilization_percent.map(f64::from)
    });
    let temperature = view.gpu_series(time.now, index, |gpu| {
        gpu.temperature_celsius.map(f64::from)
    });
    // busy never goes over 100%, but a hot gpu can go over 100 degrees.
    let ceiling = largest_value(&[&temperature], 100.0);
    LineChart {
        title,
        series: vec![
            Series {
                name: "busy %",
                color: ACCENT,
                runs: busy,
            },
            Series {
                name: "temperature C",
                color: Color::Red,
                runs: temperature,
            },
        ],
        time,
        ceiling,
        labels: number_labels(ceiling),
    }
    .draw(frame, area);
}

pub(super) fn draw_memory(
    frame: &mut Frame,
    view: &DeviceView,
    index: u32,
    time: TimeRange,
    area: Rect,
) {
    let latest = view.latest_gpu(index);
    let title = format!(
        " {} memory {} of {} ",
        label(view, index),
        optional_bytes(latest.and_then(|gpu| gpu.memory_used_bytes)),
        optional_bytes(latest.and_then(|gpu| gpu.memory_total_bytes))
    );
    let used = view.gpu_series(time.now, index, |gpu| {
        gpu.memory_used_bytes.map(|bytes| bytes as f64)
    });
    let ceiling = memory_ceiling(view, index);
    LineChart {
        title,
        series: vec![Series {
            name: "used",
            color: ACCENT,
            runs: used,
        }],
        time,
        ceiling,
        labels: byte_labels(ceiling),
    }
    .draw(frame, area);
}

fn label(view: &DeviceView, index: u32) -> String {
    match view.latest_gpu(index).and_then(|gpu| gpu.name.as_deref()) {
        Some(name) => format!("gpu {index} {name}"),
        None => format!("gpu {index}"),
    }
}

/// The top of the memory axis: the largest total the server reported, else the largest reading.
fn memory_ceiling(view: &DeviceView, index: u32) -> f64 {
    let largest_bytes = view
        .samples
        .iter()
        .flat_map(|sample| sample.gpus.iter())
        .filter(|gpu| gpu.index == index)
        .filter_map(|gpu| gpu.memory_total_bytes.or(gpu.memory_used_bytes))
        .max()
        .unwrap_or(0);
    (largest_bytes as f64).max(1.0)
}
