//! Persistent reviewer ledger, dedup/leakage awareness, append-only decisions
//! and accepted copies. Everything lives under the reviewer state directory,
//! never inside a bundle.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::brand;
use crate::bundle::{is_shard_path, FileDigest, SourceKind};
use crate::scan::Eligibility;
use crate::util::{atomic_write, now_utc, sha256_file};

pub const STATE_SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    #[default]
    Pending,
    Accepted,
    Rejected,
    NeedsFollowup,
}

impl Decision {
    pub fn parse_cli(s: &str) -> Option<Decision> {
        match s {
            "pending" => Some(Decision::Pending),
            "accept" | "accepted" => Some(Decision::Accepted),
            "reject" | "rejected" => Some(Decision::Rejected),
            "followup" | "needs_followup" | "needs-followup" => Some(Decision::NeedsFollowup),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Decision::Pending => "pending",
            Decision::Accepted => "accepted",
            Decision::Rejected => "rejected",
            Decision::NeedsFollowup => "needs_followup",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Decision::Pending => "Pending",
            Decision::Accepted => "Accepted",
            Decision::Rejected => "Rejected",
            Decision::NeedsFollowup => "Needs follow-up",
        }
    }
}

/// Compact per-bundle scan summary stored in the ledger.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct EntryStats {
    pub bundle_valid: bool,
    pub validation_passed: bool,
    pub accept_eligible: bool,
    pub rows: u64,
    pub ticks: u64,
    pub duration_s: f64,
    pub views: u64,
    pub cubes: u64,
    pub quality: String,
    pub critical_leaks: u64,
    pub validation_errors: usize,
    pub validation_warnings: usize,
    pub duplicate_blockers: usize,
    pub source_kind: String,
    /// Advisory quality alert count from the last scan (never a blocker).
    #[serde(default)]
    pub quality_alerts: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LedgerFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub entry_key: String,
    pub bundle_id: Option<String>,
    pub take_uid: Option<String>,
    pub contributor_id: Option<String>,
    pub bundle_sha256: Option<String>,
    pub content_sha256: String,
    pub source_path: String,
    pub source_kind: String,
    pub decision: Decision,
    pub note: String,
    pub tags: Vec<String>,
    /// Candidate group: `None`, `Some("train")` or `Some("eval")`.
    pub group: Option<String>,
    /// Relative path of the accepted copy under the state dir, when made.
    pub accepted_copy: Option<String>,
    pub accepted_copy_sha256: Option<String>,
    pub first_seen_utc: String,
    pub updated_at_utc: String,
    pub decided_at_utc: Option<String>,
    pub last_scan_utc: Option<String>,
    pub stats: Option<EntryStats>,
    pub blockers: Vec<String>,
    pub files: Vec<LedgerFile>,
    pub shards: Vec<LedgerFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewState {
    pub schema: u32,
    pub app: String,
    pub updated_at_utc: String,
    pub entries: BTreeMap<String, LedgerEntry>,
}

impl Default for ReviewState {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA,
            app: brand::APP_NAME.to_string(),
            updated_at_utc: now_utc(),
            entries: BTreeMap::new(),
        }
    }
}

impl ReviewState {
    /// Load `review-state.json`. A missing file yields an empty ledger; a
    /// corrupt file is an error so the reviewer never silently clobbers it.
    pub fn load(state_dir: &Path) -> Result<Self> {
        let path = state_file(state_dir);
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(&path)
            .with_context(|| format!("read {}", path.display()))?;
        let mut state: ReviewState = serde_json::from_str(&text)
            .with_context(|| format!("parse {} (refusing to overwrite it)", path.display()))?;
        if state.schema == 0 {
            state.schema = STATE_SCHEMA;
        }
        if state.schema != STATE_SCHEMA {
            bail!(
                "{} has unsupported schema {} (want {})",
                path.display(),
                state.schema,
                STATE_SCHEMA
            );
        }
        Ok(state)
    }

    pub fn save_atomic(&mut self, state_dir: &Path) -> Result<()> {
        self.schema = STATE_SCHEMA;
        self.app = brand::APP_NAME.to_string();
        self.updated_at_utc = now_utc();
        let bytes = serde_json::to_vec_pretty(self)?;
        atomic_write(&state_file(state_dir), &bytes)
            .with_context(|| format!("write {}", state_file(state_dir).display()))
    }

    /// Most recently updated entries first.
    pub fn sorted_entries(&self) -> Vec<&LedgerEntry> {
        let mut v: Vec<&LedgerEntry> = self.entries.values().collect();
        v.sort_by(|a, b| {
            b.updated_at_utc
                .cmp(&a.updated_at_utc)
                .then(a.entry_key.cmp(&b.entry_key))
        });
        v
    }
}

pub fn state_file(state_dir: &Path) -> PathBuf {
    state_dir.join("review-state.json")
}

pub fn decisions_file(state_dir: &Path) -> PathBuf {
    state_dir.join("decisions.jsonl")
}

pub fn accepted_root(state_dir: &Path) -> PathBuf {
    state_dir.join("accepted")
}

/// Ledger key: ZIP bytes SHA-256 for archives, content digest for folders.
pub fn entry_key(bundle_sha256: Option<&str>, content_sha256: &str) -> String {
    match bundle_sha256 {
        Some(z) => format!("zip:{z}"),
        None => format!("folder:{content_sha256}"),
    }
}

// ---------------------------------------------------------------------------
// Dedup / leakage awareness
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DuplicateFinding {
    pub kind: String,
    pub entry_key: String,
    pub detail: String,
    pub blocking: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct DedupReport {
    /// True when no blocking duplicate/leakage finding exists.
    pub clean: bool,
    pub same_entry_existing: bool,
    pub duplicates: Vec<DuplicateFinding>,
    pub contributor_groups_in_use: Vec<String>,
    pub notes: Vec<String>,
}

pub struct Identity<'a> {
    pub bundle_id: Option<&'a str>,
    pub take_uid: Option<&'a str>,
    pub contributor_id: Option<&'a str>,
    pub bundle_sha256: Option<&'a str>,
    pub shard_hashes: BTreeSet<&'a str>,
}

impl LedgerEntry {
    pub fn identity(&self) -> Identity<'_> {
        Identity {
            bundle_id: self.bundle_id.as_deref(),
            take_uid: self.take_uid.as_deref(),
            contributor_id: self.contributor_id.as_deref(),
            bundle_sha256: self.bundle_sha256.as_deref(),
            shard_hashes: self
                .shards
                .iter()
                .map(|s| s.sha256.as_str())
                .collect(),
        }
    }
}

/// Compare a bundle (not yet upserted, or already in the ledger under
/// `current_key`) with every *other* ledger entry. `proposed_group` overrides
/// the stored group for the bundle being accepted (`Some(None)` = ungrouped).
pub fn check_duplicates(
    state: &ReviewState,
    current_key: &str,
    id: &Identity,
    proposed_group: Option<Option<&str>>,
) -> DedupReport {
    let mut report = DedupReport {
        clean: true,
        same_entry_existing: state.entries.contains_key(current_key),
        ..DedupReport::default()
    };
    let current_stored_group = state
        .entries
        .get(current_key)
        .and_then(|e| e.group.as_deref());
    let effective_group = match proposed_group {
        Some(g) => g,
        None => current_stored_group,
    };
    let mut groups_in_use: BTreeSet<String> = BTreeSet::new();
    let push = |report: &mut DedupReport, kind: &str, other: &str, detail: String| {
        report.clean = false;
        report.duplicates.push(DuplicateFinding {
            kind: kind.to_string(),
            entry_key: other.to_string(),
            detail,
            blocking: true,
        });
    };
    for (key, other) in &state.entries {
        if key == current_key || other.decision == Decision::Rejected {
            // Rejected entries are kept for history only: they must not block
            // a corrected re-export or pin a contributor to a trained group.
            continue;
        }
        let short: String = key.chars().take(24).collect();
        if let (Some(a), Some(b)) = (id.bundle_sha256, other.bundle_sha256.as_deref()) {
            if !a.is_empty() && a == b {
                push(
                    &mut report,
                    "duplicate_bundle_sha256",
                    key,
                    format!("same ZIP SHA-256 as ledger entry {short}…"),
                );
            }
        }
        if let (Some(a), Some(b)) = (id.bundle_id, other.bundle_id.as_deref()) {
            if !a.trim().is_empty() && a == b {
                push(
                    &mut report,
                    "duplicate_bundle_id",
                    key,
                    format!("bundle_id {a:?} was already seen in ledger entry {short}…"),
                );
            }
        }
        if let (Some(a), Some(b)) = (id.take_uid, other.take_uid.as_deref()) {
            if !a.trim().is_empty() && a == b {
                push(
                    &mut report,
                    "duplicate_take_uid",
                    key,
                    format!("take_uid was already seen in ledger entry {short}…"),
                );
            }
        }
        let overlap: Vec<&str> = other
            .shards
            .iter()
            .filter(|s| id.shard_hashes.contains(s.sha256.as_str()))
            .map(|s| s.path.as_str())
            .collect();
        if !overlap.is_empty() {
            push(
                &mut report,
                "overlapping_shards",
                key,
                format!(
                    "{} shard hash(es) already seen in ledger entry {short}…",
                    overlap.len()
                ),
            );
        }
        if let (Some(a), Some(b)) = (id.contributor_id, other.contributor_id.as_deref()) {
            if !a.trim().is_empty() && a == b {
                if let Some(g2) = other.group.as_deref() {
                    groups_in_use.insert(g2.to_string());
                    if let Some(g) = effective_group {
                        if g != g2 {
                            push(
                                &mut report,
                                "contributor_group_conflict",
                                key,
                                format!(
                                    "same contributor is already in candidate group {g2:?}; cannot also assign {g:?}"
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
    report.contributor_groups_in_use = groups_in_use.into_iter().collect();
    if let Some(g) = effective_group {
        if !report.contributor_groups_in_use.is_empty()
            && !report
                .contributor_groups_in_use
                .iter()
                .any(|x| x == g)
        {
            report.notes.push(format!(
                "contributor has other bundles grouped {:?}; this bundle is grouped {g:?}",
                report.contributor_groups_in_use
            ));
        }
    }
    report
}

// ---------------------------------------------------------------------------
// Scan upsert
// ---------------------------------------------------------------------------

pub struct ScanUpsert<'a> {
    pub entry_key: &'a str,
    pub bundle_id: Option<&'a str>,
    pub take_uid: Option<&'a str>,
    pub contributor_id: Option<&'a str>,
    pub bundle_sha256: Option<&'a str>,
    pub content_sha256: &'a str,
    pub source_path: &'a str,
    pub source_kind: SourceKind,
    pub files: &'a BTreeMap<String, FileDigest>,
    pub stats: EntryStats,
    pub blockers: Vec<String>,
}

/// Insert or refresh the ledger entry for a scanned bundle. Reviewer decisions,
/// notes, tags and groups are preserved. Returns true when the entry is new.
pub fn upsert_scan(state: &mut ReviewState, scan: ScanUpsert) -> bool {
    let now = now_utc();
    let files: Vec<LedgerFile> = scan
        .files
        .iter()
        .map(|(path, d)| LedgerFile {
            path: path.clone(),
            bytes: d.bytes,
            sha256: d.sha256.clone(),
        })
        .collect();
    let shards: Vec<LedgerFile> = files
        .iter()
        .filter(|f| is_shard_path(&f.path))
        .cloned()
        .collect();
    let is_new = !state.entries.contains_key(scan.entry_key);
    let entry = state
        .entries
        .entry(scan.entry_key.to_string())
        .or_insert_with(|| LedgerEntry {
            entry_key: scan.entry_key.to_string(),
            bundle_id: None,
            take_uid: None,
            contributor_id: None,
            bundle_sha256: None,
            content_sha256: String::new(),
            source_path: String::new(),
            source_kind: scan.source_kind.as_str().to_string(),
            decision: Decision::Pending,
            note: String::new(),
            tags: Vec::new(),
            group: None,
            accepted_copy: None,
            accepted_copy_sha256: None,
            first_seen_utc: now.clone(),
            updated_at_utc: now.clone(),
            decided_at_utc: None,
            last_scan_utc: None,
            stats: None,
            blockers: Vec::new(),
            files: Vec::new(),
            shards: Vec::new(),
        });
    entry.bundle_id = scan.bundle_id.map(str::to_string);
    entry.take_uid = scan.take_uid.map(str::to_string);
    entry.contributor_id = scan.contributor_id.map(str::to_string);
    entry.bundle_sha256 = scan.bundle_sha256.map(str::to_string);
    entry.content_sha256 = scan.content_sha256.to_string();
    entry.source_path = scan.source_path.to_string();
    entry.source_kind = scan.source_kind.as_str().to_string();
    entry.last_scan_utc = Some(now.clone());
    entry.updated_at_utc = now;
    entry.stats = Some(scan.stats);
    entry.blockers = scan.blockers;
    entry.files = files;
    entry.shards = shards;
    is_new
}

// ---------------------------------------------------------------------------
// Decisions and accepted copies
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DecisionEvent {
    pub event: String,
    pub ts_utc: String,
    pub entry_key: String,
    pub bundle_id: Option<String>,
    pub take_uid: Option<String>,
    pub contributor_id: Option<String>,
    pub bundle_sha256: Option<String>,
    pub content_sha256: String,
    pub source_path: String,
    pub source_kind: String,
    pub decision: Decision,
    pub note: String,
    pub tags: Vec<String>,
    pub group: Option<String>,
    pub accepted_copy: Option<String>,
    pub acc_eligible_at_decision: bool,
    pub blockers_at_decision: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AcceptedCopyRecord {
    pub schema: u32,
    pub app: String,
    pub accepted_at_utc: String,
    pub entry_key: String,
    pub bundle_id: Option<String>,
    pub take_uid: Option<String>,
    pub contributor_id: Option<String>,
    pub source_path: String,
    pub source_kind: String,
    pub bundle_sha256: Option<String>,
    pub content_sha256: String,
    pub copied_bundle_relative: String,
    pub copied_files: Vec<LedgerFile>,
    pub decision: DecisionEvent,
}

#[derive(Clone, Debug, Default)]
pub struct DecisionRequest<'a> {
    pub decision: Decision,
    pub note: Option<&'a str>,
    pub tags: Option<Vec<String>>,
    /// `Some(None)` clears the group; `Some(Some("train"|"eval"))` sets it;
    /// `None` keeps whatever the ledger already has.
    pub group: Option<Option<&'a str>>,
    pub accept_copy: bool,
}

#[derive(Clone, Debug)]
pub struct DecisionOutcome {
    pub state: ReviewState,
    pub event: DecisionEvent,
    pub accepted_copy_path: Option<PathBuf>,
}

const MAX_NOTE_CHARS: usize = 4000;
const MAX_TAGS: usize = 32;
const MAX_TAG_CHARS: usize = 64;

fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for t in tags {
        let t: String = t.trim().chars().take(MAX_TAG_CHARS).collect();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
            if out.len() >= MAX_TAGS {
                break;
            }
        }
    }
    out
}

/// Directory name under `accepted/` derived from bundle_id, sanitized against
/// traversal, Windows reserved names and trailing dots.
pub fn safe_bundle_dir_name(bundle_id: Option<&str>, fallback_sha: &str) -> String {
    let raw = bundle_id.unwrap_or("");
    let mut out = String::new();
    for c in raw.chars() {
        if out.len() >= 80 {
            break;
        }
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.').trim_matches('_');
    let mut name = if trimmed.is_empty() {
        let tail: String = fallback_sha.chars().take(12).collect();
        format!("bundle-{tail}")
    } else {
        trimmed.to_string()
    };
    let upper = name.to_ascii_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved.contains(&upper.as_str()) {
        name = format!("_{name}");
    }
    name
}

fn copy_file_verified(src: &Path, dst: &Path, want_sha: Option<&str>) -> Result<String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = fs::File::open(src).with_context(|| format!("open {}", src.display()))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .with_context(|| format!("create {}", dst.display()))?;
    std::io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    drop(output);
    let (_, sha) = sha256_file(dst)?;
    if let Some(want) = want_sha {
        if sha != want {
            bail!("source bytes changed since scan (sha256 mismatch)");
        }
    }
    Ok(sha)
}

/// Copy the original bundle into `<state-dir>/accepted/<bundle_id>/bundle/`
/// without ever overwriting an existing accepted copy. Writes decision.json.
fn make_accepted_copy(
    state_dir: &Path,
    entry: &LedgerEntry,
    request: &DecisionRequest,
    eligibility: &Eligibility,
    now: &str,
) -> Result<(PathBuf, String, String, DecisionEvent)> {
    let root = accepted_root(state_dir);
    fs::create_dir_all(&root).with_context(|| format!("create {}", root.display()))?;
    let fallback = if entry.content_sha256.is_empty() {
        entry.bundle_sha256.as_deref().unwrap_or("000000000000")
    } else {
        entry.content_sha256.as_str()
    };
    let dir_name = safe_bundle_dir_name(entry.bundle_id.as_deref(), fallback);
    let dest = root.join(&dir_name);
    // Exclusive create: never overwrite an existing accepted copy.
    match fs::create_dir(&dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            bail!(
                "accepted copy already exists at {}; refusing to overwrite",
                dest.display()
            );
        }
        Err(e) => {
            return Err(e).with_context(|| format!("create {}", dest.display()));
        }
    }
    let cleanup = |dest: &Path| {
        let _ = fs::remove_dir_all(dest);
    };
    let source = Path::new(&entry.source_path);
    let bundle_dest = dest.join("bundle");
    if let Err(e) = fs::create_dir(&bundle_dest) {
        cleanup(&dest);
        return Err(e).with_context(|| format!("create {}", bundle_dest.display()));
    }
    let copied_relative: String;
    let copied_sha: String;
    match entry.source_kind.as_str() {
        "zip" => {
            let Some(fname) = source.file_name().map(|n| n.to_string_lossy().to_string()) else {
                cleanup(&dest);
                bail!("source path has no file name: {}", source.display());
            };
            let out_path = bundle_dest.join(&fname);
            match copy_file_verified(source, &out_path, entry.bundle_sha256.as_deref()) {
                Ok(sha) => copied_sha = sha,
                Err(e) => {
                    cleanup(&dest);
                    return Err(e.context("copy original ZIP into accepted folder"));
                }
            }
            // Preserve the optional sibling .sha256 alongside the copy.
            let mut sib_os = source.as_os_str().to_os_string();
            sib_os.push(".sha256");
            let sib = PathBuf::from(sib_os);
            if sib.is_file() {
                let mut out_name = fname.clone();
                out_name.push_str(".sha256");
                let _ = fs::copy(&sib, bundle_dest.join(out_name));
            }
            copied_relative = format!("bundle/{fname}");
        }
        "folder" => {
            for f in &entry.files {
                let rel = &f.path;
                if crate::bundle::path_safety_error(rel).is_some() {
                    cleanup(&dest);
                    bail!("refusing to copy unsafe relative path {rel:?}");
                }
                let src = source.join(rel);
                let dst = bundle_dest.join(rel);
                if let Some(parent) = dst.parent() {
                    if let Err(e) = fs::create_dir_all(parent) {
                        cleanup(&dest);
                        return Err(e.into());
                    }
                }
                if let Err(e) = copy_file_verified(&src, &dst, Some(&f.sha256)) {
                    cleanup(&dest);
                    return Err(e.context(format!("copy {rel} into accepted folder")));
                }
            }
            copied_sha = entry.content_sha256.clone();
            copied_relative = "bundle/".to_string();
        }
        other => {
            cleanup(&dest);
            bail!("unknown source kind {other:?}");
        }
    }
    let accepted_copy_rel = format!("accepted/{dir_name}");
    let event = DecisionEvent {
        event: "decision".into(),
        ts_utc: now.to_string(),
        entry_key: entry.entry_key.clone(),
        bundle_id: entry.bundle_id.clone(),
        take_uid: entry.take_uid.clone(),
        contributor_id: entry.contributor_id.clone(),
        bundle_sha256: entry.bundle_sha256.clone(),
        content_sha256: entry.content_sha256.clone(),
        source_path: entry.source_path.clone(),
        source_kind: entry.source_kind.clone(),
        decision: Decision::Accepted,
        note: request
            .note
            .map(|n| n.chars().take(MAX_NOTE_CHARS).collect())
            .unwrap_or_else(|| entry.note.clone()),
        tags: request
            .tags
            .clone()
            .map(normalize_tags)
            .unwrap_or_else(|| entry.tags.clone()),
        group: match request.group {
            Some(g) => g.map(str::to_string),
            None => entry.group.clone(),
        },
        accepted_copy: Some(accepted_copy_rel.clone()),
        acc_eligible_at_decision: eligibility.accept_eligible,
        blockers_at_decision: eligibility.blockers.clone(),
    };
    let record = AcceptedCopyRecord {
        schema: 1,
        app: brand::APP_NAME.to_string(),
        accepted_at_utc: now.to_string(),
        entry_key: entry.entry_key.clone(),
        bundle_id: entry.bundle_id.clone(),
        take_uid: entry.take_uid.clone(),
        contributor_id: entry.contributor_id.clone(),
        source_path: entry.source_path.clone(),
        source_kind: entry.source_kind.clone(),
        bundle_sha256: entry.bundle_sha256.clone(),
        content_sha256: entry.content_sha256.clone(),
        copied_bundle_relative: copied_relative,
        copied_files: entry.files.clone(),
        decision: event.clone(),
    };
    let bytes = match serde_json::to_vec_pretty(&record) {
        Ok(b) => b,
        Err(e) => {
            cleanup(&dest);
            return Err(e.into());
        }
    };
    if let Err(e) = atomic_write(&dest.join("decision.json"), &bytes) {
        cleanup(&dest);
        return Err(anyhow::anyhow!("write accepted decision.json: {e}"));
    }
    Ok((dest, accepted_copy_rel, copied_sha, event))
}

fn append_decision_event(state_dir: &Path, event: &DecisionEvent) -> Result<()> {
    fs::create_dir_all(state_dir)
        .with_context(|| format!("create state dir {}", state_dir.display()))?;
    let path = decisions_file(state_dir);
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    f.write_all(&line)?;
    f.flush()?;
    let _ = f.sync_data();
    Ok(())
}

/// Record a decision for a ledger entry. Accept requires the passed
/// eligibility to be true and no duplicate/leakage conflict under the chosen
/// group. `--accept-copy` copies the original bundle first, never overwriting.
pub fn decide(
    state_dir: &Path,
    entry_key: &str,
    request: &DecisionRequest,
    eligibility: &Eligibility,
) -> Result<DecisionOutcome> {
    if request.accept_copy && request.decision != Decision::Accepted {
        bail!("--accept-copy is only valid with the accept decision");
    }
    if let Some(Some(g)) = request.group {
        if g != "train" && g != "eval" {
            bail!("candidate group must be \"train\" or \"eval\" (got {g:?})");
        }
    }
    let mut state = ReviewState::load(state_dir)?;
    let Some(entry) = state.entries.get(entry_key).cloned() else {
        bail!("bundle is not in the ledger ({entry_key}); run `scan` first");
    };
    let now = now_utc();

    if request.decision == Decision::Accepted {
        if !eligibility.accept_eligible {
            let why = if eligibility.blockers.is_empty() {
                "scan is not accept-eligible".to_string()
            } else {
                eligibility.blockers.join("; ")
            };
            bail!("accept blocked: {why}");
        }
        let id = entry.identity();
        let proposed = request.group.map(|g| g.map(|s| s.to_string()));
        let proposed_ref = proposed.as_ref().map(|g| g.as_deref());
        let dedup = check_duplicates(&state, entry_key, &id, proposed_ref);
        if !dedup.clean {
            let why: Vec<String> = dedup
                .duplicates
                .iter()
                .map(|d| format!("{}: {}", d.kind, d.detail))
                .collect();
            bail!("accept blocked by duplicate/leakage check: {}", why.join("; "));
        }
    }

    let mut accepted_copy_rel: Option<String> = None;
    let mut accepted_copy_sha: Option<String> = None;
    let mut accepted_copy_path: Option<PathBuf> = None;
    let event: DecisionEvent;

    if request.accept_copy {
        let (dest, rel, sha, copy_event) =
            make_accepted_copy(state_dir, &entry, request, eligibility, &now)?;
        accepted_copy_rel = Some(rel);
        accepted_copy_sha = Some(sha);
        accepted_copy_path = Some(dest);
        event = copy_event;
    } else {
        event = DecisionEvent {
            event: "decision".into(),
            ts_utc: now.clone(),
            entry_key: entry.entry_key.clone(),
            bundle_id: entry.bundle_id.clone(),
            take_uid: entry.take_uid.clone(),
            contributor_id: entry.contributor_id.clone(),
            bundle_sha256: entry.bundle_sha256.clone(),
            content_sha256: entry.content_sha256.clone(),
            source_path: entry.source_path.clone(),
            source_kind: entry.source_kind.clone(),
            decision: request.decision,
            note: request
                .note
                .map(|n| n.chars().take(MAX_NOTE_CHARS).collect())
                .unwrap_or_else(|| entry.note.clone()),
            tags: request
                .tags
                .clone()
                .map(normalize_tags)
                .unwrap_or_else(|| entry.tags.clone()),
            group: match request.group {
                Some(g) => g.map(str::to_string),
                None => entry.group.clone(),
            },
            accepted_copy: None,
            acc_eligible_at_decision: eligibility.accept_eligible,
            blockers_at_decision: eligibility.blockers.clone(),
        };
    }

    // Append-only decision log first, then the latest-state snapshot.
    append_decision_event(state_dir, &event)?;

    let e = state
        .entries
        .get_mut(entry_key)
        .context("ledger entry vanished")?;
    e.decision = event.decision;
    e.note = event.note.clone();
    e.tags = event.tags.clone();
    e.group = event.group.clone();
    e.decided_at_utc = Some(now.clone());
    e.updated_at_utc = now;
    if let Some(rel) = accepted_copy_rel {
        e.accepted_copy = Some(rel);
        e.accepted_copy_sha256 = accepted_copy_sha;
    }
    state.save_atomic(state_dir)?;

    Ok(DecisionOutcome {
        state,
        event,
        accepted_copy_path,
    })
}

/// Count decision events in `decisions.jsonl` (0 when absent); also validates
/// that each line is JSON.
pub fn decision_event_count(state_dir: &Path) -> Result<usize> {
    let path = decisions_file(state_dir);
    if !path.exists() {
        return Ok(0);
    }
    let text = fs::read_to_string(&path)?;
    let mut n = 0usize;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let _: Value = serde_json::from_str(line)
            .with_context(|| format!("{}:{}: invalid decision event", path.display(), i + 1))?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn entry(key: &str) -> LedgerEntry {
        LedgerEntry {
            entry_key: key.into(),
            bundle_id: Some("bundle-a".into()),
            take_uid: Some("take-a".into()),
            contributor_id: Some("contrib-a".into()),
            bundle_sha256: Some("a".repeat(64)),
            content_sha256: "c".repeat(64),
            source_path: "a.zip".into(),
            source_kind: "zip".into(),
            decision: Decision::Pending,
            note: String::new(),
            tags: Vec::new(),
            group: None,
            accepted_copy: None,
            accepted_copy_sha256: None,
            first_seen_utc: "2026-01-01T00:00Z".into(),
            updated_at_utc: "2026-01-01T00:00Z".into(),
            decided_at_utc: None,
            last_scan_utc: None,
            stats: None,
            blockers: Vec::new(),
            files: vec![
                LedgerFile { path: "manifest.json".into(), bytes: 1, sha256: "m".into() },
                LedgerFile { path: "take/000001.jsonl".into(), bytes: 1, sha256: "shard-1".into() },
            ],
            shards: vec![
                LedgerFile { path: "take/000001.jsonl".into(), bytes: 1, sha256: "shard-1".into() },
            ],
        }
    }

    fn state_with_a(group: Option<&str>) -> ReviewState {
        let mut st = ReviewState::default();
        let mut e = entry("zip:a");
        e.group = group.map(str::to_string);
        st.entries.insert("zip:a".into(), e);
        st
    }

    #[test]
    fn duplicates_and_contributor_group_conflict_detected() {
        // Same bundle_id / take_uid / shard hash, different key.
        let st = state_with_a(Some("train"));
        let shards: BTreeSet<&str> = ["shard-1"].into_iter().collect();
        let id = Identity {
            bundle_id: Some("bundle-a"),
            take_uid: Some("take-a"),
            contributor_id: Some("contrib-a"),
            bundle_sha256: None,
            shard_hashes: shards,
        };
        let r = check_duplicates(&st, "zip:b", &id, Some(Some("train")));
        assert!(!r.clean);
        let kinds: Vec<&str> = r.duplicates.iter().map(|d| d.kind.as_str()).collect();
        assert!(kinds.contains(&"duplicate_bundle_id"), "{kinds:?}");
        assert!(kinds.contains(&"duplicate_take_uid"), "{kinds:?}");
        assert!(kinds.contains(&"overlapping_shards"), "{kinds:?}");
        assert!(r.duplicates.iter().all(|d| d.blocking));
        assert_eq!(r.contributor_groups_in_use, vec!["train".to_string()]);

        // Same contributor assigned to the other split is a group conflict.
        let shards2: BTreeSet<&str> = ["shard-2"].into_iter().collect();
        let id2 = Identity {
            bundle_id: Some("bundle-b"),
            take_uid: Some("take-b"),
            contributor_id: Some("contrib-a"),
            bundle_sha256: None,
            shard_hashes: shards2,
        };
        let conflict = check_duplicates(&st, "zip:b", &id2, Some(Some("eval")));
        assert!(!conflict.clean);
        assert!(conflict
            .duplicates
            .iter()
            .all(|d| d.kind == "contributor_group_conflict"));
        // Same group is fine and reports the existing group.
        let same = check_duplicates(&st, "zip:b", &id2, Some(Some("train")));
        assert!(same.clean, "{:?}", same.duplicates);
        assert_eq!(same.contributor_groups_in_use, vec!["train".to_string()]);
        // Ungrouped is fine.
        assert!(check_duplicates(&st, "zip:b", &id2, Some(None)).clean);
        // Different contributor, IDs and shards is clean.
        let id3 = Identity {
            bundle_id: Some("bundle-c"),
            take_uid: Some("take-c"),
            contributor_id: Some("contrib-c"),
            bundle_sha256: None,
            shard_hashes: BTreeSet::new(),
        };
        assert!(check_duplicates(&st, "zip:c", &id3, Some(Some("eval"))).clean);
    }

    #[test]
    fn rejected_entries_do_not_block_duplicates_or_contributor_groups() {
        let sha = "a".repeat(64);
        let id = Identity {
            bundle_id: Some("bundle-a"),
            take_uid: Some("take-a"),
            contributor_id: Some("contrib-a"),
            bundle_sha256: Some(sha.as_str()),
            shard_hashes: ["shard-1"].into_iter().collect(),
        };
        for decision in [Decision::Pending, Decision::NeedsFollowup, Decision::Accepted] {
            let mut st = state_with_a(Some("train"));
            st.entries.get_mut("zip:a").unwrap().decision = decision;
            let r = check_duplicates(&st, "zip:b", &id, Some(Some("eval")));
            assert!(!r.clean, "{decision:?} must still block");
            assert_eq!(r.contributor_groups_in_use, vec!["train".to_string()]);
        }
        let mut st = state_with_a(Some("train"));
        st.entries.get_mut("zip:a").unwrap().decision = Decision::Rejected;
        let r = check_duplicates(&st, "zip:b", &id, Some(Some("eval")));
        assert!(r.clean, "{:?}", r.duplicates);
        assert!(r.duplicates.is_empty());
        assert!(r.contributor_groups_in_use.is_empty());
        let _ = st;
    }

    #[test]
    fn same_entry_is_not_a_duplicate_but_is_flagged_existing() {
        let st = state_with_a(None);
        let sha = "a".repeat(64);
        let id = Identity {
            bundle_id: Some("bundle-a"),
            take_uid: Some("take-a"),
            contributor_id: Some("contrib-a"),
            bundle_sha256: Some(sha.as_str()),
            shard_hashes: ["shard-1"].into_iter().collect(),
        };
        let r = check_duplicates(&st, "zip:a", &id, None);
        assert!(r.same_entry_existing);
        assert!(r.clean, "{:?}", r.duplicates);
        assert!(r.duplicates.is_empty());
    }

    #[test]
    fn safe_bundle_dir_names_cannot_traverse_or_use_reserved_names() {
        assert_eq!(safe_bundle_dir_name(Some("abc-123"), "x"), "abc-123");
        let traversal = safe_bundle_dir_name(Some("../../etc"), "x");
        assert!(!traversal.contains('/') && !traversal.contains('\\'));
        assert_ne!(traversal, "..");
        assert_eq!(traversal, ".._etc");
        assert_eq!(safe_bundle_dir_name(Some("a/b\\c:d*e"), "x"), "a_b_c_d_e");
        assert_eq!(safe_bundle_dir_name(Some("CON"), "x"), "_CON");
        assert_eq!(safe_bundle_dir_name(Some(""), "0123456789abcdef"), "bundle-0123456789ab");
        assert_eq!(safe_bundle_dir_name(None, "0123456789abcdef"), "bundle-0123456789ab");
        assert!(!safe_bundle_dir_name(Some(".."), "abcdef012345").contains(".."));
        assert!(!safe_bundle_dir_name(Some(""), "abcdef012345").is_empty());
    }

    #[test]
    fn ledger_load_missing_is_empty_and_corrupt_is_an_error() {
        let dir = TempDir::new().unwrap();
        let st = ReviewState::load(dir.path()).unwrap();
        assert!(st.entries.is_empty());
        assert_eq!(st.schema, STATE_SCHEMA);
        fs::write(state_file(dir.path()), b"{ broken").unwrap();
        assert!(ReviewState::load(dir.path()).is_err());
        // Atomic save leaves no temp files behind.
        let mut st = state_with_a(None);
        st.save_atomic(dir.path()).unwrap();
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["review-state.json".to_string()]);
        assert_eq!(ReviewState::load(dir.path()).unwrap().entries.len(), 1);
        let _ = entry("zip:x");
    }

    #[test]
    fn old_entry_stats_without_quality_alerts_still_load() {
        let stats = EntryStats {
            rows: 24,
            quality: "good".into(),
            source_kind: "zip".into(),
            ..EntryStats::default()
        };
        let mut v = serde_json::to_value(&stats).unwrap();
        v.as_object_mut().unwrap().remove("quality_alerts");
        let old: EntryStats = serde_json::from_value(v).unwrap();
        assert_eq!(old.rows, 24);
        assert_eq!(old.quality_alerts, 0);

        // A whole state file written before the additive field existed loads
        // and keeps schema 1.
        let mut st = state_with_a(None);
        st.entries.get_mut("zip:a").unwrap().stats = Some(stats);
        let mut state_v = serde_json::to_value(&st).unwrap();
        let stats_v = state_v["entries"]["zip:a"]["stats"].as_object_mut().unwrap();
        stats_v.remove("quality_alerts");
        assert!(!stats_v.contains_key("quality_alerts"));
        let old_state: ReviewState = serde_json::from_value(state_v).unwrap();
        assert_eq!(old_state.schema, STATE_SCHEMA);
        let loaded = old_state.entries.get("zip:a").unwrap();
        assert_eq!(loaded.stats.as_ref().unwrap().quality_alerts, 0);
    }
}
