//! The environment variables Piramid reads, without their secrets.

use super::report::Report;

// better hide one too many than one too few. somebody will paste this file in a public issue.
/// Substrings matched case-insensitively against env var names to redact their values.
const SECRET_MARKERS: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "DSN",
    "CREDENTIAL",
    "AUTH",
];

/// Environment variables Piramid reads, by prefix, reported beside the resolved config.
const REPORTED_PREFIXES: &[&str] = &["PIRAMID_", "CONFIG_FILE", "OPENAI_API_KEY"];

pub(super) fn add_environment(report: &mut Report) {
    report.section("Environment", 0);
    let mut variables: Vec<(String, String)> = std::env::vars()
        .filter(|(name, _)| is_reported(name))
        .collect();
    variables.sort();

    if variables.is_empty() {
        report.line("(none set)");
    }
    for (name, value) in variables {
        if is_secret(&name) {
            // the length helps: "0 chars" or "3 chars" already tells you the key was not set
            // right, without showing it.
            report.line(format!("{name}=<redacted, {} chars>", value.len()));
        } else {
            report.line(format!("{name}={value}"));
        }
    }
    report.blank();
}

fn is_reported(name: &str) -> bool {
    REPORTED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    SECRET_MARKERS.iter().any(|marker| name.contains(marker))
}
