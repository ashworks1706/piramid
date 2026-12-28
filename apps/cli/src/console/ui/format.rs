//! Numbers and text the way the console writes them.

/// A count with thousands separators.
pub fn thousands(count: usize) -> String {
    thousands_u64(count as u64)
}

/// A u64 count with thousands separators.
pub fn thousands_u64(count: u64) -> String {
    let digits = count.to_string();
    let mut separated = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        let digits_left = digits.len() - index;
        if index > 0 && digits_left.is_multiple_of(3) {
            separated.push(',');
        }
        separated.push(digit);
    }
    separated
}

/// A byte count at the largest unit that keeps it under four digits.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{count} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A millisecond measurement, or a placeholder when nothing has been measured.
pub fn millis(latency_ms: Option<f32>) -> String {
    latency_ms.map_or_else(|| "none".to_owned(), |value| format!("{value:.2} ms"))
}

/// A microsecond measurement rendered in milliseconds.
pub fn micros(latency_us: u64) -> String {
    format!("{:.2} ms", latency_us as f64 / 1000.0)
}

/// A span of seconds at the coarsest unit that still says something.
pub fn duration(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// A byte reading, or a phrase saying it was not measured.
pub(super) fn optional_bytes(count: Option<u64>) -> String {
    count.map_or_else(unmeasured, bytes)
}

/// A percentage reading, or a phrase saying it was not measured.
pub(super) fn percent(value: Option<f32>) -> String {
    value.map_or_else(unmeasured, |percent| format!("{percent:.1}%"))
}

/// A temperature reading in degrees Celsius, or a phrase saying it was not measured.
pub(super) fn celsius(value: Option<f32>) -> String {
    value.map_or_else(unmeasured, |degrees| format!("{degrees:.0} C"))
}

/// The phrase shown in place of a reading the server did not report.
pub(super) fn unmeasured() -> String {
    "not reported".to_owned()
}

/// Text cut to width characters, ending in an ellipsis when something was cut.
pub(super) fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut shortened: String = text.chars().take(width.saturating_sub(1)).collect();
    shortened.push('…');
    shortened
}
