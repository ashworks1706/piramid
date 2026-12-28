//! What this binary is: its version, features and compute strategies.

use super::report::{on_off, Report};
use crate::compute::strategies;

/// Whether this build carries the inference-candle feature.
pub(super) const INFERENCE_CANDLE: bool = cfg!(feature = "inference-candle");

pub(super) fn add_version(report: &mut Report) {
    report.section("Version", 10);
    report.field("piramid", env!("CARGO_PKG_VERSION"));
    report.field("target", std::env::consts::ARCH);
    report.field("os", std::env::consts::OS);
    report.blank();
}

pub(super) fn add_features(report: &mut Report) {
    report.section("Build features", 19);
    report.field("gpu-cuda", on_off(cfg!(feature = "gpu-cuda")));
    report.field("inference-candle", on_off(INFERENCE_CANDLE));
    report.field("otel", on_off(cfg!(feature = "otel")));
    report.blank();
}

pub(super) fn add_compute_strategies(report: &mut Report) {
    report.section("Compute strategies", 11);
    for strategy in strategies::all() {
        let availability = if strategy.is_available() {
            "available"
        } else {
            "unavailable"
        };
        report.field(strategy.name(), availability);
    }
    report.blank();
}
