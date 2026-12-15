//! Command-line interface: strict flag parsing, scan / decision / list
//! subcommands and help text. Unknown flags fail loudly with exit code 2.

use std::path::PathBuf;

use crate::brand;
use crate::bundle::CheckStatus;
use crate::ledger::{self, Decision, DecisionRequest, ReviewState};
use crate::scan::{self, ScanOutcome};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help,
    Gui {
        state_dir: Option<PathBuf>,
    },
    Scan {
        bundle: PathBuf,
        state_dir: Option<PathBuf>,
        json: bool,
    },
    Decision {
        bundle: PathBuf,
        decision: Decision,
        note: Option<String>,
        tags: Vec<String>,
        /// `Some(None)` = clear group; `Some(Some(g))` = set group.
        group: Option<Option<String>>,
        accept_copy: bool,
        state_dir: Option<PathBuf>,
        json: bool,
    },
    List {
        state_dir: Option<PathBuf>,
        json: bool,
    },
}

pub fn help_text() -> String {
    format!(
        "{name} {version} — {tagline}\n\
\n\
USAGE\n\
  {bin}                                                     open the desktop reviewer (GUI)\n\
  {bin} gui [--state-dir DIR]                               open the GUI with a state folder override\n\
  {bin} scan <bundle.zip|dir> [--state-dir DIR] [--json]    verify, validate, leak-scan, dedup; record in ledger\n\
  {bin} decision <bundle> <decision> [options]              record a review decision\n\
  {bin} list [--state-dir DIR] [--json]                     list ledger entries\n\
  {bin} --help                                              show this help\n\
\n\
DECISIONS\n\
  accept | reject | followup | pending\n\
  Options for `decision`:\n\
    --note TEXT          local note kept in the ledger (never uploaded)\n\
    --tag TAG            local tag; may be repeated\n\
    --group train|eval|none   candidate group used for train/eval leakage checks\n\
    --accept-copy        with `accept` only: copy the original bundle to\n\
                         <state-dir>/accepted/<bundle_id>/ (never overwrites)\n\
    --state-dir DIR      override the state folder\n\
    --json               print the recorded event as JSON\n\
\n\
ACCEPT RULES (fail closed)\n\
  accept is refused unless the manifest hashes verify, independent validation\n\
  passes, there are no critical leak findings, and the bundle is not a duplicate\n\
  / train-eval leakage conflict in the ledger. Reject/followup/pending only\n\
  record a decision; nothing is uploaded and no network is ever used.\n\
\n\
STATE FOLDER\n\
  Default: {default_state}\n\
  Contains review-state.json (atomic), decisions.jsonl (append-only),\n\
  accepted/<bundle_id>/ copies and a transient cache/ work folder.\n\
\n\
OTHER\n\
  `scan` exits 0 when the scan completed (the report says whether the bundle is\n\
  accept-eligible), 1 on I/O or ledger errors, 2 on usage errors.\n\
  `decision` exits 0 on success, 1 when refused/blocked, 2 on usage errors.\n\
  The GUI opens at 900x600; `--help` is available as `-h` too.",
        name = brand::APP_NAME,
        version = env!("CARGO_PKG_VERSION"),
        tagline = brand::TAGLINE,
        bin = brand::CLI_BIN,
        default_state = brand::default_state_dir().display(),
    )
}

fn value_after(
    tokens: &[String],
    i: &mut usize,
    inline: Option<&str>,
    flag: &str,
) -> Result<String, String> {
    if let Some(v) = inline {
        if v.is_empty() {
            return Err(format!("{flag} requires a non-empty value"));
        }
        return Ok(v.to_string());
    }
    *i += 1;
    tokens
        .get(*i)
        .cloned()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn is_flag(t: &str) -> bool {
    t.starts_with('-') && t != "-"
}

/// Parse argv (without the program name). Unknown flags/extra arguments are
/// errors; nothing is silently ignored.
pub fn parse_args(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Ok(Command::Gui { state_dir: None });
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        return Ok(Command::Help);
    }
    let sub = args[0].as_str();
    let rest = &args[1..];
    match sub {
        "help" => Ok(Command::Help),
        "gui" => parse_gui(rest),
        "scan" => parse_scan(rest),
        "decision" => parse_decision(rest),
        "list" => parse_list(rest),
        other if is_flag(other) => Err(format!("unknown option {other:?}")),
        other => Err(format!(
            "unknown subcommand {other:?}; expected scan, decision, list or gui"
        )),
    }
}

fn parse_gui(rest: &[String]) -> Result<Command, String> {
    let mut state_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < rest.len() {
        let t = rest[i].as_str();
        if t == "--state-dir" {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, None, "--state-dir")?));
        } else if let Some(v) = t.strip_prefix("--state-dir=") {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, Some(v), "--state-dir")?));
        } else if is_flag(t) {
            return Err(format!("unknown flag {t:?} for gui"));
        } else {
            return Err(format!("unexpected argument {t:?} for gui"));
        }
        i += 1;
    }
    Ok(Command::Gui { state_dir })
}

fn parse_scan(rest: &[String]) -> Result<Command, String> {
    let mut bundle: Option<PathBuf> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0;
    while i < rest.len() {
        let t = rest[i].as_str();
        if t == "--state-dir" {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, None, "--state-dir")?));
        } else if let Some(v) = t.strip_prefix("--state-dir=") {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, Some(v), "--state-dir")?));
        } else if t == "--json" {
            json = true;
        } else if is_flag(t) {
            return Err(format!("unknown flag {t:?} for scan"));
        } else if bundle.is_none() {
            bundle = Some(PathBuf::from(t));
        } else {
            return Err(format!("unexpected extra argument {t:?} for scan"));
        }
        i += 1;
    }
    let Some(bundle) = bundle else {
        return Err("scan requires <bundle.zip|dir>".into());
    };
    Ok(Command::Scan {
        bundle,
        state_dir,
        json,
    })
}

fn parse_decision(rest: &[String]) -> Result<Command, String> {
    let mut positionals: Vec<String> = Vec::new();
    let mut state_dir: Option<PathBuf> = None;
    let mut note: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut group_raw: Option<String> = None;
    let mut accept_copy = false;
    let mut json = false;
    let mut i = 0;
    while i < rest.len() {
        let t = rest[i].as_str();
        if t == "--state-dir" {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, None, "--state-dir")?));
        } else if let Some(v) = t.strip_prefix("--state-dir=") {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, Some(v), "--state-dir")?));
        } else if t == "--note" {
            note = Some(value_after(rest, &mut i, None, "--note")?);
        } else if let Some(v) = t.strip_prefix("--note=") {
            note = Some(value_after(rest, &mut i, Some(v), "--note")?);
        } else if t == "--tag" {
            tags.push(value_after(rest, &mut i, None, "--tag")?);
        } else if let Some(v) = t.strip_prefix("--tag=") {
            tags.push(value_after(rest, &mut i, Some(v), "--tag")?);
        } else if t == "--group" {
            group_raw = Some(value_after(rest, &mut i, None, "--group")?);
        } else if let Some(v) = t.strip_prefix("--group=") {
            group_raw = Some(value_after(rest, &mut i, Some(v), "--group")?);
        } else if t == "--accept-copy" {
            accept_copy = true;
        } else if t == "--json" {
            json = true;
        } else if is_flag(t) {
            return Err(format!("unknown flag {t:?} for decision"));
        } else {
            positionals.push(t.to_string());
        }
        i += 1;
    }
    if positionals.len() != 2 {
        return Err(
            "decision requires <bundle> and one of accept|reject|followup|pending".into(),
        );
    }
    let bundle = PathBuf::from(&positionals[0]);
    let decision = Decision::parse_cli(&positionals[1]).ok_or_else(|| {
        format!(
            "unknown decision {:?}; expected accept, reject, followup or pending",
            positionals[1]
        )
    })?;
    if accept_copy && decision != Decision::Accepted {
        return Err("--accept-copy is only valid with the accept decision".into());
    }
    let group = match group_raw.as_deref() {
        None => None,
        Some("none") => Some(None),
        Some("train") => Some(Some("train".to_string())),
        Some("eval") => Some(Some("eval".to_string())),
        Some(other) => {
            return Err(format!(
                "--group must be train, eval or none (got {other:?})"
            ))
        }
    };
    Ok(Command::Decision {
        bundle,
        decision,
        note,
        tags,
        group,
        accept_copy,
        state_dir,
        json,
    })
}

fn parse_list(rest: &[String]) -> Result<Command, String> {
    let mut state_dir: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0;
    while i < rest.len() {
        let t = rest[i].as_str();
        if t == "--state-dir" {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, None, "--state-dir")?));
        } else if let Some(v) = t.strip_prefix("--state-dir=") {
            state_dir = Some(PathBuf::from(value_after(rest, &mut i, Some(v), "--state-dir")?));
        } else if t == "--json" {
            json = true;
        } else if is_flag(t) {
            return Err(format!("unknown flag {t:?} for list"));
        } else {
            return Err(format!("unexpected argument {t:?} for list"));
        }
        i += 1;
    }
    Ok(Command::List { state_dir, json })
}

pub fn resolve_state_dir(opt: Option<PathBuf>) -> PathBuf {
    opt.unwrap_or_else(brand::default_state_dir)
}

fn status_tag(status: CheckStatus) -> &'static str {
    match status {
        CheckStatus::Pass => "[PASS]",
        CheckStatus::Fail => "[FAIL]",
        CheckStatus::Warn => "[WARN]",
        CheckStatus::Info => "[INFO]",
    }
}

/// Human-readable full scan report.
pub fn render_scan_text(o: &ScanOutcome) -> String {
    let r = &o.report;
    let mut s = String::new();
    s.push_str(&format!("{} — scan report\n", brand::window_title()));
    s.push_str(&format!(
        "Source: {} ({})\n",
        r.source_path, r.source_kind
    ));
    s.push_str(&format!("Entry key: {}\n", r.entry_key));
    match &r.bundle_sha256 {
        Some(z) => s.push_str(&format!("ZIP SHA-256: {z}\n")),
        None => s.push_str("ZIP SHA-256: (not applicable: extracted folder input)\n"),
    }
    if let Some(sib) = &r.sibling_sha256 {
        s.push_str(&format!(
            "Sibling .sha256: {:?} — {}\n",
            sib.status, sib.detail
        ));
    }
    s.push_str(&format!("Content SHA-256: {}\n", r.content_sha256));
    match r.manifest_first {
        Some(true) => s.push_str("Manifest first ZIP entry: yes\n"),
        Some(false) => s.push_str("Manifest first ZIP entry: NO (warning, not fatal)\n"),
        None => {}
    }
    s.push('\n');
    if r.eligibility.accept_eligible {
        s.push_str("ELIGIBILITY: READY TO ACCEPT\n");
    } else {
        s.push_str("ELIGIBILITY: BLOCKED\n");
        for b in &r.eligibility.blockers {
            s.push_str(&format!("  - {b}\n"));
        }
    }
    s.push('\n');
    s.push_str("CHECKLIST\n");
    for c in &r.checks {
        s.push_str(&format!("  {} {} — {}\n", status_tag(c.status), c.label, c.detail));
    }

    let v = &r.validation;
    s.push_str("\nINDEPENDENT VALIDATION\n");
    s.push_str(&format!(
        "  passed={} rows={} ticks={} duration_s={:.3} shards={} quality={:?}\n",
        v.passed, v.rows, v.ticks, v.duration_s, v.shards, v.quality
    ));
    s.push_str(&format!(
        "  eye_frames={} view_pct={:.2} cubes={} cube_pct={:.2} full_state_pct={:.2}\n",
        v.views, v.view_pct, v.cubes, v.cube_pct, v.view_state_pct
    ));
    s.push_str(&format!(
        "  dropped={} state_errors={} write_errors={} bytes={} tick_gaps={} gap_ticks={}\n",
        v.dropped, v.state_errors, v.write_errors, v.bytes, v.tick_gaps, v.gap_ticks
    ));
    s.push_str(&format!(
        "  moving_rows={} looking_rows={} jump_rows={} dig_rows={} place_rows={} slot_rows={}\n",
        v.moving_rows, v.looking_rows, v.jump_rows, v.dig_rows, v.place_rows, v.slot_rows
    ));
    s.push_str(&format!(
        "  errors={} warnings={} errors_dropped={}\n",
        v.errors.len(),
        v.warnings.len(),
        v.errors_dropped
    ));
    for e in &v.errors {
        s.push_str(&format!("  ERROR: {e}\n"));
    }
    for w in &v.warnings {
        s.push_str(&format!("  WARNING: {w}\n"));
    }
    if !v.consistency.disagreements.is_empty() {
        s.push_str("  SUMMARY DISAGREEMENTS\n");
        for d in &v.consistency.disagreements {
            s.push_str(&format!(
                "    - {} {}: reported {} vs computed {}\n",
                d.source, d.field, d.reported, d.computed
            ));
        }
    }
    if !r.verification.errors.is_empty() {
        s.push_str("\nVERIFICATION ERRORS\n");
        for e in &r.verification.errors {
            s.push_str(&format!("  - {e}\n"));
        }
    }
    if !r.verification.warnings.is_empty() {
        s.push_str("\nVERIFICATION WARNINGS\n");
        for w in &r.verification.warnings {
            s.push_str(&format!("  - {w}\n"));
        }
    }

    s.push_str(&format!(
        "\nLEAK SCAN ({} critical, {} warning across {} file(s))\n",
        r.leaks.critical_count, r.leaks.warning_count, r.leaks.scanned_files
    ));
    if r.leaks.findings.is_empty() {
        s.push_str("  none\n");
    }
    for f in &r.leaks.findings {
        let loc = match f.line {
            Some(l) => format!("{}:{}", f.file, l),
            None => f.file.clone(),
        };
        s.push_str(&format!(
            "  [{:?}] {} at {} — {}\n",
            f.severity, f.category, loc, f.detail
        ));
    }
    if r.leaks.findings_dropped > 0 {
        s.push_str(&format!("  ({} further findings dropped at cap)\n", r.leaks.findings_dropped));
    }

    s.push_str("\nDUPLICATE / LEAKAGE CHECK\n");
    if r.dedup.duplicates.is_empty() {
        s.push_str("  clean\n");
    }
    for d in &r.dedup.duplicates {
        s.push_str(&format!("  - {}: {}\n", d.kind, d.detail));
    }
    if !r.dedup.contributor_groups_in_use.is_empty() {
        s.push_str(&format!(
            "  contributor groups already in use: {:?}\n",
            r.dedup.contributor_groups_in_use
        ));
    }
    for n in &r.dedup.notes {
        s.push_str(&format!("  note: {n}\n"));
    }

    s.push_str(&format!(
        "\nPREVIEW FRAMES: {} decoded eye frame(s) kept (first {})\n",
        o.preview.len(),
        crate::validate::MAX_PREVIEW_FRAMES
    ));
    for (i, f) in o.preview.iter().enumerate() {
        s.push_str(&format!(
            "  frame {} tick {} view_tick {:?} palette_ids={:?} entity_cells={}\n",
            i + 1,
            f.tick,
            f.view_tick,
            f.palette_ids(),
            f.entity_cells()
        ));
    }

    s.push_str(&format!(
        "\nLEDGER: entry {} recorded={} new={} previous_decision={:?}\n",
        r.ledger.entry_key, r.ledger.recorded, r.ledger.new_entry, r.ledger.previous_decision
    ));
    s.push_str(&format!("Validator scope: {}\n", r.validator_scope));
    s
}

fn exec_scan(bundle: &PathBuf, state_dir: Option<PathBuf>, json: bool) -> i32 {
    let sd = resolve_state_dir(state_dir);
    let outcome = match scan::scan_bundle(bundle, &sd, true) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: scan failed: {e:#}");
            return 1;
        }
    };
    if json {
        match serde_json::to_string_pretty(&outcome.report) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("error: serialize report: {e}");
                return 1;
            }
        }
    } else {
        print!("{}", render_scan_text(&outcome));
    }
    0
}

fn exec_decision(
    bundle: &PathBuf,
    decision: Decision,
    note: Option<&str>,
    tags: &[String],
    group: Option<Option<String>>,
    accept_copy: bool,
    state_dir: Option<PathBuf>,
    json: bool,
) -> i32 {
    let sd = resolve_state_dir(state_dir);
    // Fresh scan so accept decisions use current verification, validation,
    // leak findings and duplicate status.
    let outcome = match scan::scan_bundle(bundle, &sd, true) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: scan failed: {e:#}");
            return 1;
        }
    };
    let report = &outcome.report;
    let group_ref: Option<Option<&str>> = group.as_ref().map(|g| g.as_deref());
    let req = DecisionRequest {
        decision,
        note,
        tags: if tags.is_empty() {
            None
        } else {
            Some(tags.to_vec())
        },
        group: group_ref,
        accept_copy,
    };
    match ledger::decide(&sd, &report.entry_key, &req, &report.eligibility) {
        Ok(done) => {
            if json {
                let value = serde_json::json!({
                    "state_file": ledger::state_file(&sd).to_string_lossy(),
                    "decisions_file": ledger::decisions_file(&sd).to_string_lossy(),
                    "accepted_copy_path": done.accepted_copy_path.as_ref().map(|p| p.to_string_lossy().to_string()),
                    "event": done.event,
                });
                match serde_json::to_string_pretty(&value) {
                    Ok(t) => println!("{t}"),
                    Err(e) => {
                        eprintln!("error: serialize event: {e}");
                        return 1;
                    }
                }
            } else {
                println!(
                    "Recorded decision {} for {} (bundle_id {}, take_uid {})",
                    done.event.decision.as_str(),
                    done.event.entry_key,
                    done.event.bundle_id.as_deref().unwrap_or("?"),
                    done.event.take_uid.as_deref().unwrap_or("?")
                );
                if let Some(p) = &done.accepted_copy_path {
                    println!("Accepted copy: {}", p.display());
                }
                if let Some(g) = &done.event.group {
                    println!("Candidate group: {g}");
                }
                if !done.event.note.is_empty() {
                    println!("Note: {}", done.event.note);
                }
                if !done.event.tags.is_empty() {
                    println!("Tags: {}", done.event.tags.join(", "));
                }
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    }
}

fn exec_list(state_dir: Option<PathBuf>, json: bool) -> i32 {
    let sd = resolve_state_dir(state_dir);
    let state = match ReviewState::load(&sd) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e:#}");
            return 1;
        }
    };
    if json {
        match serde_json::to_string_pretty(&state) {
            Ok(t) => println!("{t}"),
            Err(e) => {
                eprintln!("error: serialize ledger: {e}");
                return 1;
            }
        }
        return 0;
    }
    let entries = state.sorted_entries();
    if entries.is_empty() {
        println!(
            "No bundles reviewed yet. State folder: {}",
            sd.display()
        );
        return 0;
    }
    println!("{} bundle(s) in {}", entries.len(), sd.display());
    for e in entries {
        let eligible = e
            .stats
            .as_ref()
            .map(|s| if s.accept_eligible { "eligible" } else { "blocked" })
            .unwrap_or("unscanned");
        println!(
            "- {} [{}] {} | bundle_id={} take_uid={} | {} | updated {}",
            e.decision.label(),
            eligible,
            e.entry_key,
            e.bundle_id.as_deref().unwrap_or("?"),
            e.take_uid.as_deref().unwrap_or("?"),
            e.source_path,
            e.updated_at_utc
        );
        if !e.note.is_empty() {
            println!("    note: {}", e.note);
        }
        if !e.tags.is_empty() {
            println!("    tags: {}", e.tags.join(", "));
        }
        if let Some(g) = &e.group {
            println!("    group: {g}");
        }
        if let Some(c) = &e.accepted_copy {
            println!("    accepted_copy: {c}");
        }
        if !e.blockers.is_empty() {
            println!("    blockers: {}", e.blockers.join("; "));
        }
    }
    0
}

/// Run a non-GUI command and return the process exit code.
pub fn run_cli(cmd: Command) -> i32 {
    match cmd {
        Command::Help => {
            println!("{}", help_text());
            0
        }
        Command::Gui { .. } => 2, // main handles GUI launch
        Command::Scan {
            bundle,
            state_dir,
            json,
        } => exec_scan(&bundle, state_dir, json),
        Command::Decision {
            bundle,
            decision,
            note,
            tags,
            group,
            accept_copy,
            state_dir,
            json,
        } => exec_decision(
            &bundle,
            decision,
            note.as_deref(),
            &tags,
            group,
            accept_copy,
            state_dir,
            json,
        ),
        Command::List { state_dir, json } => exec_list(state_dir, json),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parser_accepts_required_forms_and_rejects_unknown_flags() {
        assert_eq!(parse_args(&[]).unwrap(), Command::Gui { state_dir: None });
        assert_eq!(parse_args(&sv(&["--help"])).unwrap(), Command::Help);
        assert_eq!(
            parse_args(&sv(&["scan", "b.zip", "--json", "--state-dir", "sd"])).unwrap(),
            Command::Scan {
                bundle: PathBuf::from("b.zip"),
                state_dir: Some(PathBuf::from("sd")),
                json: true
            }
        );
        assert_eq!(
            parse_args(&sv(&[
                "decision", "b.zip", "accept", "--note", "looks good", "--accept-copy",
                "--state-dir=sd"
            ]))
            .unwrap(),
            Command::Decision {
                bundle: PathBuf::from("b.zip"),
                decision: Decision::Accepted,
                note: Some("looks good".into()),
                tags: vec![],
                group: None,
                accept_copy: true,
                state_dir: Some(PathBuf::from("sd")),
                json: false
            }
        );
        assert_eq!(
            parse_args(&sv(&["list", "--json"])).unwrap(),
            Command::List {
                state_dir: None,
                json: true
            }
        );
        assert!(parse_args(&sv(&["scan", "b.zip", "--bogus"])).is_err());
        assert!(parse_args(&sv(&["scan", "b.zip", "extra"])).is_err());
        assert!(parse_args(&sv(&["decision", "b.zip", "accept", "--accept-copy", "--nope"])).is_err());
        assert!(parse_args(&sv(&["decision", "b.zip", "accept", "--group", "dev"])).is_err());
        assert!(parse_args(&sv(&["decision", "b.zip", "reject", "--accept-copy"])).is_err());
        assert!(parse_args(&sv(&["decision", "b.zip", "maybe"])).is_err());
        assert!(parse_args(&sv(&["frobnicate"])).is_err());
        assert!(parse_args(&sv(&["scan"])).is_err());
        assert!(parse_args(&sv(&["list", "--state-dir"])).is_err());
    }
}
