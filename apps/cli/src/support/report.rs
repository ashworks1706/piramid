//! The text of the bundle, written section by section.

use std::fmt::Display;

/// A markdown report of titled sections with aligned name and value lines.
#[derive(Default)]
pub(super) struct Report {
    text: String,
    /// Columns the names of the current section take.
    name_width: usize,
}

impl Report {
    /// Starts a section whose names are padded to name_width columns.
    pub fn section(&mut self, title: &str, name_width: usize) {
        self.name_width = name_width;
        self.line(format!("## {title}"));
        self.blank();
    }

    /// Starts a part of the current section, padded on its own.
    pub fn subsection(&mut self, title: &str, name_width: usize) {
        self.name_width = name_width;
        self.line(format!("### {title}"));
    }

    /// One name and its value.
    pub fn field(&mut self, name: &str, value: impl Display) {
        let width = self.name_width;
        self.line(format!("{name:<width$}{value}"));
    }

    /// One line of text.
    pub fn line(&mut self, text: impl AsRef<str>) {
        self.text.push_str(text.as_ref());
        self.text.push('\n');
    }

    /// An empty line.
    pub fn blank(&mut self) {
        self.text.push('\n');
    }

    /// Text that ends with its own line break, fenced as YAML.
    pub fn yaml(&mut self, yaml: &str) {
        self.line("```yaml");
        self.text.push_str(yaml);
        self.line("```");
    }

    pub fn into_text(self) -> String {
        self.text
    }
}

/// On or off, for a switch.
pub(super) fn on_off(enabled: bool) -> &'static str {
    if enabled {
        "on"
    } else {
        "off"
    }
}

/// The value as text, or what its absence means.
pub(super) fn value_or(value: Option<impl ToString>, absent: &str) -> String {
    value.map_or_else(|| absent.to_owned(), |value| value.to_string())
}
