use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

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

/// A 10-hour take can legitimately take a while to check, but a wedged
/// validator must not hang validation/export forever.
pub const VALIDATOR_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub fn run_check(bundle: &BundlePaths, take_dir: &Path) -> Result<Report> {
    run_check_with_timeout(bundle, take_dir, VALIDATOR_TIMEOUT)
}

fn run_check_with_timeout(
    bundle: &BundlePaths,
    take_dir: &Path,
    timeout: Duration,
) -> Result<Report> {
    let mut cmd = Command::new(&bundle.validator);
    cmd.arg("dataset")
        .arg("check")
        .arg("--dir")
        .arg(take_dir)
        .arg("--json")
        .arg("--min-minutes")
        .arg("0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("run {}", bundle.validator.display()))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().context("wait for validator")? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    anyhow::bail!(
                        "validator timed out after {} seconds: {}",
                        timeout.as_secs(),
                        bundle.validator.display()
                    );
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    };
    let stdout_bytes = out_thread
        .join()
        .map_err(|_| anyhow::anyhow!("validator stdout reader panicked"))?;
    let stderr_bytes = err_thread
        .join()
        .map_err(|_| anyhow::anyhow!("validator stderr reader panicked"))?;
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    let report: Report = serde_json::from_str(stdout.trim()).with_context(|| {
        format!(
            "parse validator JSON (exit {:?})\nstdout:\n{}\nstderr:\n{}",
            status.code(),
            stdout,
            stderr
        )
    })?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usable_requires_passed_rows_ticks_and_no_errors() {
        let base = Report {
            passed: true,
            rows: 10,
            ticks: 10,
            ..Report::default()
        };
        assert!(base.usable());
        assert!(!Report { passed: false, ..base.clone() }.usable());
        assert!(!Report { rows: 0, ..base.clone() }.usable());
        assert!(!Report { ticks: 0, ..base.clone() }.usable());
        assert!(!Report { errors_dropped: 1, ..base.clone() }.usable());
        assert!(!Report { errors: vec!["bad".into()], ..base.clone() }.usable());
    }

    #[test]
    fn summary_truncates_long_lists_and_counts_dropped_errors() {
        let report = Report {
            passed: false,
            errors: (0..60).map(|i| format!("error {i}")).collect(),
            warnings: (0..55).map(|i| format!("warning {i}")).collect(),
            errors_dropped: 4,
            ..Report::default()
        };
        let summary = report.summary();
        assert_eq!(summary.errors, 64);
        assert_eq!(summary.error_lines.len(), 50);
        assert_eq!(summary.warning_lines.len(), 50);
        assert!(!summary.passed);
    }
}
