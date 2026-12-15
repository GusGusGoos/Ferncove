use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::model::ValidationSummary;
use crate::paths::BundlePaths;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Report {
    pub dir: String,
    pub take: String,
    pub player: String,
    pub quality: String,
    pub note: String,
    pub rows: u64,
    pub ticks: u64,
    pub duration_s: f64,
    pub shards: usize,
    pub dropped: u64,
    pub state_errors: u64,
    pub write_errors: u64,
    pub views: u64,
    pub cubes: u64,
    pub view_state_ok: u64,
    pub view_pct: f64,
    pub cube_pct: f64,
    pub view_state_pct: f64,
    pub moving_rows: u64,
    pub looking_rows: u64,
    pub jump_rows: u64,
    pub dig_rows: u64,
    pub place_rows: u64,
    pub slot_rows: u64,
    pub bytes: u64,
    pub bytes_per_row: f64,
    pub projected_10h_bytes: f64,
    pub tick_gaps: u64,
    pub gap_ticks: u64,
    pub errors: Vec<String>,
    pub errors_dropped: u64,
    pub warnings: Vec<String>,
    pub passed: bool,
    pub acceptance: Vec<String>,
}

impl Report {
    pub fn usable(&self) -> bool {
        self.passed
            && self.errors_dropped == 0
            && self.errors.is_empty()
            && self.rows > 0
            && self.ticks > 0
    }

    pub fn summary(&self) -> ValidationSummary {
        ValidationSummary {
            passed: self.usable(),
            errors: self.errors.len() as u64 + self.errors_dropped,
            warnings: self.warnings.len() as u64,
            rows: self.rows,
            ticks: self.ticks,
            duration_s: self.duration_s,
            view_pct: self.view_pct,
            cube_pct: self.cube_pct,
            view_state_pct: self.view_state_pct,
            dropped: self.dropped,
            state_errors: self.state_errors,
            write_errors: self.write_errors,
            bytes: self.bytes,
            quality: self.quality.clone(),
            warning_lines: self.warnings.iter().take(50).cloned().collect(),
            error_lines: self.errors.iter().take(50).cloned().collect(),
        }
    }
}

pub fn run_check(bundle: &BundlePaths, take_dir: &Path) -> Result<Report> {
    let mut cmd = Command::new(&bundle.validator);
    cmd.arg("dataset")
        .arg("check")
        .arg("--dir")
        .arg(take_dir)
        .arg("--json")
        .arg("--min-minutes")
        .arg("0");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .with_context(|| format!("run {}", bundle.validator.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let report: Report = serde_json::from_str(stdout.trim()).with_context(|| {
        format!(
            "parse validator JSON (exit {:?})\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            stdout,
            stderr
        )
    })?;
    Ok(report)
}
