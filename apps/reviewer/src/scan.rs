//! End-to-end scan of one bundle: safe open + manifest verification,
//! independent validation, leak scan, dedup against the ledger and report
//! assembly. This is the single code path used by both the CLI and the GUI.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::brand;
use crate::bundle::{
    self, is_shard_path, CheckItem, CheckStatus, Limits, SiblingCheck, SourceKind, VerificationReport,
};
use crate::leaks::LeakReport;
use crate::ledger::{self, DedupReport, EntryStats, Identity, ReviewState, ScanUpsert};
use crate::util::now_utc;
use crate::validate::{
    self, ActionDist, ValidationReport, MAX_PREVIEW_FRAMES, VALIDATOR_SCOPE,
};
use crate::view::{PreviewFrame, PreviewFrameInfo};

pub const REPORT_SCHEMA: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Eligibility {
    pub accept_eligible: bool,
    pub blockers: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct LedgerInfo {
    pub entry_key: String,
    pub recorded: bool,
    pub new_entry: bool,
    pub previous_decision: Option<String>,
    pub previous_note: Option<String>,
    pub previous_group: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanReport {
    pub app: String,
    pub report_schema: u32,
    pub scanned_at_utc: String,
    pub source_path: String,
    pub source_kind: String,
    pub entry_key: String,
    pub bundle_sha256: Option<String>,
    pub content_sha256: String,
    pub manifest_first: Option<bool>,
    pub sibling_sha256: Option<SiblingCheck>,
    /// Combined verification + validation + leak + dedup checklist.
    pub checks: Vec<CheckItem>,
    pub verification: VerificationReport,
    pub validation: ValidationReport,
    pub leaks: LeakReport,
    pub dedup: DedupReport,
    pub eligibility: Eligibility,
    pub preview_frames: Vec<PreviewFrameInfo>,
    pub ledger: LedgerInfo,
    pub validator_scope: String,
}

/// Scan report plus the decoded preview frames and action histogram for the
/// GUI (the full grids are not duplicated inside `ScanReport`).
#[derive(Clone, Debug)]
pub struct ScanOutcome {
    pub report: ScanReport,
    pub preview: Vec<PreviewFrame>,
    pub action_dist: ActionDist,
}

fn compute_eligibility(
    verification_valid: bool,
    verification_errors: usize,
    validation: &ValidationReport,
    leaks: &LeakReport,
    dedup: &DedupReport,
) -> Eligibility {
    let mut blockers = Vec::new();
    if !verification_valid {
        blockers.push(format!(
            "bundle verification failed ({verification_errors} error(s))"
        ));
    }
    if !validation.passed {
        let total_errors = validation.errors.len() as u64 + validation.errors_dropped;
        let dis = validation.consistency.disagreements.len();
        blockers.push(format!(
            "independent validation failed ({total_errors} error(s), {dis} summary disagreement(s))"
        ));
    }
    if leaks.critical_count > 0 {
        blockers.push(format!(
            "{} critical leak finding(s)",
            leaks.critical_count
        ));
    }
    if !dedup.clean {
        for d in &dedup.duplicates {
            blockers.push(format!("duplicate/leakage: {} ({})", d.kind, d.detail));
        }
    }
    Eligibility {
        accept_eligible: blockers.is_empty(),
        blockers,
    }
}

fn scan_checklist(
    verification: &VerificationReport,
    validation: &ValidationReport,
    leaks: &LeakReport,
    dedup: &DedupReport,
) -> Vec<CheckItem> {
    let mut checks = verification.checks.clone();
    let total_errors = validation.errors.len() as u64 + validation.errors_dropped;
    checks.push(CheckItem::new(
        "independent_validation",
        "Independent validation passed",
        if validation.passed {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        format!(
            "{} rows, {} ticks, {:.3} s, {} eye frames ({:.1}%), {} cubes ({:.1}%), {:.1}% full state; {} error(s), {} warning(s)",
            validation.rows,
            validation.ticks,
            validation.duration_s,
            validation.views,
            validation.view_pct,
            validation.cubes,
            validation.cube_pct,
            validation.view_state_pct,
            total_errors,
            validation.warnings.len()
        ),
    ));
    let dis = &validation.consistency.disagreements;
    checks.push(CheckItem::new(
        "report_consistency",
        "Agrees with report.json + manifest summaries",
        if dis.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        if dis.is_empty() {
            "report.json, manifest.validation and manifest.take match the independent recomputation".to_string()
        } else {
            format!(
                "{} disagreement(s); first: {} {} reported {} vs computed {}",
                dis.len(),
                dis[0].source,
                dis[0].field,
                dis[0].reported,
                dis[0].computed
            )
        },
    ));
    checks.push(CheckItem::new(
        "leak_scan",
        "Leak scan (paths, names, notes, wall-clock, player refs)",
        if leaks.critical_count == 0 {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        format!(
            "{} critical, {} warning(s) across {} scanned file(s){}",
            leaks.critical_count,
            leaks.warning_count,
            leaks.scanned_files,
            if leaks.findings_dropped > 0 {
                format!(", {} further findings dropped", leaks.findings_dropped)
            } else {
                String::new()
            }
        ),
    ));
    checks.push(CheckItem::new(
        "dedup",
        "No duplicate bundle / take / shard or train-eval leak",
        if dedup.clean {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        if dedup.clean {
            if dedup.same_entry_existing {
                "no conflict with other ledger entries (same bundle already in ledger)".to_string()
            } else {
                "no duplicate bundle_id, take_uid, ZIP hash, shard hash or group conflict".to_string()
            }
        } else {
            dedup
                .duplicates
                .iter()
                .map(|d| format!("{}: {}", d.kind, d.detail))
                .collect::<Vec<_>>()
                .join("; ")
        },
    ));
    let q = &validation.quality_signals;
    checks.push(CheckItem::new(
        "data_quality",
        "Gameplay quality signals (advisory only, never blocks acceptance)",
        if q.alerts.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Warn
        },
        if q.alerts.is_empty() {
            format!(
                "no heuristic alerts; {} death transition(s), {} dead row(s), {} idle row(s) (longest run {}), {} action change(s) (longest same-action run {}), {} yaw reversal(s), {} position jump(s), {} dimension change(s)",
                q.death_events,
                q.dead_rows,
                q.idle_rows,
                q.longest_idle_run,
                q.action_change_rows,
                q.longest_same_action_run,
                q.yaw_reversals,
                q.position_jumps,
                q.dimension_changes
            )
        } else {
            format!(
                "{} advisory alert(s): {} — inspect for data quality, not a privacy or integrity failure",
                q.alerts.len(),
                q.alerts
                    .iter()
                    .map(|a| a.code.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    ));
    checks
}

/// Scan a bundle using the default safety limits and record it in the ledger.
pub fn scan_bundle(source: &Path, state_dir: &Path, record: bool) -> Result<ScanOutcome> {
    scan_bundle_with_limits(source, state_dir, record, &Limits::default())
}

/// Scan a bundle with explicit limits (tests lower the caps).
pub fn scan_bundle_with_limits(
    source: &Path,
    state_dir: &Path,
    record: bool,
    limits: &Limits,
) -> Result<ScanOutcome> {
    let source_abs = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
    let mut state = ReviewState::load(state_dir)?;

    let is_zip = fs::metadata(source)
        .with_context(|| format!("cannot access {}", source.display()))?
        .is_file();
    let cache_root = state_dir.join("cache");
    let work_guard: Option<TempDir> = if is_zip {
        let guard = if fs::create_dir_all(&cache_root).is_ok() {
            tempfile::Builder::new()
                .prefix("scan-")
                .tempdir_in(&cache_root)
                .context("create reviewer cache work folder")?
        } else {
            tempfile::Builder::new()
                .prefix("ferncove-review-scan-")
                .tempdir()
                .context("create temporary work folder")?
        };
        Some(guard)
    } else {
        None
    };
    let dest_root = match &work_guard {
        Some(g) => g.path().to_path_buf(),
        None => cache_root.join("unused-folder-workdir"),
    };

    let verified = bundle::verify_input(source, &dest_root, limits)?;
    let manifest_value = validate::read_manifest_value(&verified.work_dir);
    let (val_out, leak_report) = validate::validate_take_with_leaks(
        &verified.work_dir,
        manifest_value.as_ref(),
        MAX_PREVIEW_FRAMES,
    );

    let v = &verified.report;
    let key = ledger::entry_key(v.zip_sha256.as_deref(), &v.content_sha256);
    let shard_hashes: BTreeSet<&str> = verified
        .files
        .iter()
        .filter(|(p, _)| is_shard_path(p))
        .map(|(_, d)| d.sha256.as_str())
        .collect();
    let identity = Identity {
        bundle_id: v.bundle_id.as_deref(),
        take_uid: v.take_uid.as_deref(),
        contributor_id: v.contributor_id.as_deref(),
        bundle_sha256: v.zip_sha256.as_deref(),
        shard_hashes,
    };
    let dedup = ledger::check_duplicates(&state, &key, &identity, None);
    let eligibility = compute_eligibility(
        v.valid,
        v.errors.len(),
        &val_out.report,
        &leak_report,
        &dedup,
    );
    let checks = scan_checklist(v, &val_out.report, &leak_report, &dedup);

    let mut ledger_info = LedgerInfo {
        entry_key: key.clone(),
        recorded: false,
        new_entry: false,
        previous_decision: None,
        previous_note: None,
        previous_group: None,
    };
    if let Some(prev) = state.entries.get(&key) {
        ledger_info.previous_decision = Some(prev.decision.as_str().to_string());
        ledger_info.previous_note = Some(prev.note.clone());
        ledger_info.previous_group = prev.group.clone();
    }

    if record {
        let stats = EntryStats {
            bundle_valid: v.valid,
            validation_passed: val_out.report.passed,
            accept_eligible: eligibility.accept_eligible,
            rows: val_out.report.rows,
            ticks: val_out.report.ticks,
            duration_s: val_out.report.duration_s,
            views: val_out.report.views,
            cubes: val_out.report.cubes,
            quality: val_out.report.quality.clone(),
            critical_leaks: leak_report.critical_count,
            validation_errors: val_out.report.errors.len()
                + val_out.report.errors_dropped as usize,
            validation_warnings: val_out.report.warnings.len(),
            duplicate_blockers: dedup.duplicates.len(),
            source_kind: verified.source_kind.as_str().to_string(),
            quality_alerts: val_out.report.quality_signals.alerts.len(),
        };
        let is_new = ledger::upsert_scan(
            &mut state,
            ScanUpsert {
                entry_key: &key,
                bundle_id: v.bundle_id.as_deref(),
                take_uid: v.take_uid.as_deref(),
                contributor_id: v.contributor_id.as_deref(),
                bundle_sha256: v.zip_sha256.as_deref(),
                content_sha256: &v.content_sha256,
                source_path: &source_abs.to_string_lossy(),
                source_kind: verified.source_kind,
                files: &verified.files,
                stats,
                blockers: eligibility.blockers.clone(),
            },
        );
        state.save_atomic(state_dir)?;
        ledger_info.recorded = true;
        ledger_info.new_entry = is_new;
    }

    let preview_frames: Vec<PreviewFrameInfo> = val_out.preview.iter().map(|f| f.info()).collect();
    let source_kind = match verified.source_kind {
        SourceKind::Zip => "zip",
        SourceKind::Folder => "folder",
    };
    let report = ScanReport {
        app: brand::APP_NAME.to_string(),
        report_schema: REPORT_SCHEMA,
        scanned_at_utc: now_utc(),
        source_path: source_abs.to_string_lossy().to_string(),
        source_kind: source_kind.to_string(),
        entry_key: key,
        bundle_sha256: v.zip_sha256.clone(),
        content_sha256: v.content_sha256.clone(),
        manifest_first: v.manifest_first,
        sibling_sha256: v.sibling_sha256.clone(),
        checks,
        verification: verified.report.clone(),
        validation: val_out.report.clone(),
        leaks: leak_report,
        dedup,
        eligibility,
        preview_frames,
        ledger: ledger_info,
        validator_scope: VALIDATOR_SCOPE.to_string(),
    };
    Ok(ScanOutcome {
        report,
        preview: val_out.preview,
        action_dist: val_out.report.action_dist.clone(),
    })
}

/// Re-run a scan and return the refreshed ledger too (used by the GUI).
pub fn scan_and_reload(
    source: &Path,
    state_dir: &Path,
) -> Result<(ScanOutcome, ReviewState)> {
    let outcome = scan_bundle(source, state_dir, true)?;
    let state = ReviewState::load(state_dir)?;
    Ok((outcome, state))
}

/// Helper for listing: path of the default work/cache root (documented only).
pub fn cache_root(state_dir: &Path) -> PathBuf {
    state_dir.join("cache")
}
