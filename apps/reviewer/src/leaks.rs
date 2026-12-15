//! Leak scan over bundle payload text (manifest, take/meta.json, take shards).
//!
//! Findings report exact categories and locations only — never the matched
//! value — so the reviewer report does not itself become a secret store.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bundle::{MANIFEST_NAME, MAX_MANIFEST_BYTES};
use crate::util::{read_capped_to_string, read_line_capped, strip_bom, CappedLine};
use crate::validate::{MAX_LINE_BYTES, MAX_META_BYTES};

pub const MAX_LEAK_FINDINGS: usize = 500;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Warning,
    Info,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LeakFinding {
    pub severity: Severity,
    /// Exact pattern category (e.g. `windows_absolute_path`, `row_name_field`).
    pub category: String,
    pub file: String,
    pub line: Option<u64>,
    /// Description of where the pattern occurred; never contains the matched
    /// secret value.
    pub detail: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LeakReport {
    pub scanned_files: usize,
    pub critical_count: u64,
    pub warning_count: u64,
    pub findings: Vec<LeakFinding>,
    pub findings_dropped: u64,
    pub clean: bool,
}

struct Collector {
    findings: Vec<LeakFinding>,
    seen: BTreeSet<(String, String, Option<u64>, String)>,
    critical: u64,
    warning: u64,
    dropped: u64,
}

impl Collector {
    fn new() -> Self {
        Self {
            findings: Vec::new(),
            seen: BTreeSet::new(),
            critical: 0,
            warning: 0,
            dropped: 0,
        }
    }

    fn add(&mut self, severity: Severity, category: &str, file: &str, line: Option<u64>, detail: impl Into<String>) {
        let detail = detail.into();
        if !self
            .seen
            .insert((category.to_string(), file.to_string(), line, detail.clone()))
        {
            return;
        }
        match severity {
            Severity::Critical => self.critical += 1,
            Severity::Warning => self.warning += 1,
            Severity::Info => {}
        }
        if self.findings.len() < MAX_LEAK_FINDINGS {
            self.findings.push(LeakFinding {
                severity,
                category: category.to_string(),
                file: file.to_string(),
                line,
                detail,
            });
        } else {
            self.dropped += 1;
        }
    }
}

/// Textual leak patterns shared by all payload files. Returns
/// `(category, safe detail)` pairs; the matched text is never returned.
pub fn scan_text_patterns(line: &str) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut drive = false;
    for i in 0..bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic()
            && i + 2 < bytes.len()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
        {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                drive = true;
                break;
            }
        }
    }
    if drive {
        out.push(("windows_absolute_path", "drive-letter absolute path"));
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("users\\") || lower.contains("users/") {
        out.push(("windows_users_path", "Users directory path"));
    }
    if lower.contains("appdata") {
        out.push(("windows_appdata_path", "AppData/LOCALAPPDATA reference"));
    }
    if lower.contains("player:") {
        out.push(("player_entity_reference", "player: entity reference"));
    }
    out
}

/// True when the JSON key `"key"` is followed by optional whitespace and `:`.
/// Used only as a fallback on lines that do not parse as JSON; escaped
/// `\"key\"` inside string values is not matched because a backslash follows
/// the closing quote.
pub fn json_key_present(line: &str, key: &str) -> bool {
    let needle = format!("\"{key}\"");
    let bytes = line.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = line[from..].find(&needle) {
        let start = from + pos;
        let mut i = start + needle.len();
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b':' {
            return true;
        }
        from = start + 1;
    }
    false
}

fn walk_keys<'a>(value: &'a Value, path: &str, f: &mut impl FnMut(&str, &str, &'a Value)) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let child = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                f(&child, k, v);
                walk_keys(v, &child, f);
            }
        }
        Value::Array(arr) => {
            for (i, v) in arr.iter().enumerate() {
                let child = format!("{path}[{i}]");
                walk_keys(v, &child, f);
            }
        }
        _ => {}
    }
}

fn allowed_nested_name(path: &str) -> bool {
    if path == "wielded.name" || path == "br_target.name" {
        return true;
    }
    if let Some(rest) = path.strip_prefix("view.entities[") {
        if let Some(idx) = rest.strip_suffix("].name") {
            return !idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit());
        }
    }
    false
}

fn is_entity_guid_path(path: &str) -> bool {
    if path == "br_target.guid" {
        return true;
    }
    if let Some(rest) = path.strip_prefix("view.entities[") {
        if let Some(idx) = rest.strip_suffix("].guid") {
            return !idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit());
        }
    }
    false
}

fn scan_row_line(col: &mut Collector, file: &str, line_no: u64, line: &str) {
    for (cat, detail) in scan_text_patterns(line) {
        col.add(Severity::Critical, cat, file, Some(line_no), detail);
    }
    match serde_json::from_str::<Value>(line) {
        Ok(v @ Value::Object(_)) => {
            let mut issues: Vec<(&'static str, String)> = Vec::new();
            walk_keys(&v, "", &mut |path, key, _val| match key {
                "name" => {
                    if path == "name" {
                        issues.push(("row_name_field", "forbidden row field at top-level 'name'".into()));
                    } else if !allowed_nested_name(path) {
                        issues.push(("name_field_nested", format!("unexpected 'name' key at {path}")));
                    }
                }
                "note" | "notes" => issues.push(("row_note_field", format!("forbidden 'note' field at {path}"))),
                "task" => issues.push(("row_task_field", format!("forbidden 'task' field at {path}"))),
                "goal_dir" => issues.push(("row_goal_dir_field", format!("forbidden 'goal_dir' field at {path}"))),
                "goal_dist" => issues.push(("row_goal_dist_field", format!("forbidden 'goal_dist' field at {path}"))),
                "t" => issues.push(("wall_clock_t_field", format!("wall-clock 't' field at {path}"))),
                "quality" => issues.push(("row_quality_field", format!("row-level 'quality' leftover at {path}"))),
                "guid" => {
                    if is_entity_guid_path(path) {
                        issues.push(("entity_guid_field", format!("entity 'guid' leftover at {path}")));
                    }
                }
                _ => {}
            });
            for (cat, detail) in issues {
                col.add(Severity::Critical, cat, file, Some(line_no), detail);
            }
        }
        _ => {
            // Parse failure or non-object row: fall back to raw key patterns.
            for (key, cat) in [
                ("name", "row_name_field"),
                ("note", "row_note_field"),
                ("task", "row_task_field"),
                ("goal_dir", "row_goal_dir_field"),
                ("goal_dist", "row_goal_dist_field"),
                ("t", "wall_clock_t_field"),
            ] {
                if json_key_present(line, key) {
                    col.add(
                        Severity::Critical,
                        cat,
                        file,
                        Some(line_no),
                        format!("raw '\"{key}\"' field in unparsable row"),
                    );
                }
            }
        }
    }
}

fn is_known_meta_key(key: &str) -> bool {
    matches!(
        key,
        "v" | "schema"
            | "take"
            | "take_uid"
            | "quality"
            | "quality_source"
            | "ticks"
            | "dropped"
            | "shards"
            | "write_errors"
            | "state_errors"
            | "tick_hz"
            | "eye_hz"
            | "vox16_hz"
            | "convention"
            | "bridge_obs"
            | "finalized"
            | "recovered"
    )
}

fn is_safe_token(s: &str, min: usize, max: usize) -> bool {
    let len = s.len();
    len >= min
        && len <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

fn looks_like_person_name(raw: &str) -> bool {
    let s = raw.trim();
    if s.len() < 2 || s.len() > 64 {
        return false;
    }
    if s.contains(':') || s.contains('/') || s.contains('\\') || s.contains('@') {
        return false;
    }
    let tokens: Vec<&str> = s.split_whitespace().collect();
    if tokens.len() >= 2 {
        return tokens.iter().all(|t| {
            let mut chars = t.chars();
            match chars.next() {
                Some(c) if c.is_uppercase() => {
                    chars.all(|c| c.is_alphabetic() || c == '-' || c == '\'')
                }
                _ => false,
            }
        });
    }
    if tokens.len() == 1 {
        let t = tokens[0];
        let mut chars = t.chars();
        if let Some(c) = chars.next() {
            if c.is_uppercase() && t.chars().count() >= 3 && t.chars().all(|c| c.is_alphabetic()) {
                return true;
            }
        }
    }
    false
}

fn meta_forbidden_category(key: &str) -> Option<&'static str> {
    match key {
        "name" | "display_name" | "player" | "player_name" | "alias" | "author" | "email" => {
            Some("meta_identity_field")
        }
        "note" | "notes" => Some("meta_note_field"),
        "started" | "ended" | "t" | "timestamp" | "created_at" | "wall_clock" => {
            Some("meta_wall_clock_field")
        }
        "session_id" | "world_id" => Some("meta_session_field"),
        "task" | "goal_dir" | "goal_dist" => Some("meta_task_field"),
        _ => None,
    }
}

fn scan_meta_value(col: &mut Collector, file: &str, value: &Value) {
    let mut findings: Vec<(Severity, &'static str, String)> = Vec::new();
    walk_keys(value, "", &mut |path, key, val| {
        if let Some(cat) = meta_forbidden_category(key) {
            findings.push((
                Severity::Critical,
                cat,
                format!("forbidden field in take metadata at {path}"),
            ));
        } else if !is_known_meta_key(key) {
            if let Some(s) = val.as_str() {
                if looks_like_person_name(s) {
                    findings.push((
                        Severity::Critical,
                        "meta_display_name_like",
                        format!("display-name-looking text in unexpected field at {path}"),
                    ));
                } else {
                    findings.push((
                        Severity::Warning,
                        "meta_unexpected_field",
                        format!("unexpected field at {path}"),
                    ));
                }
            } else {
                findings.push((
                    Severity::Warning,
                    "meta_unexpected_field",
                    format!("unexpected field at {path}"),
                ));
            }
        } else if let Some(s) = val.as_str() {
            match key {
                "take" | "take_uid" => {
                    if !is_safe_token(s, 8, 80) {
                        findings.push((
                            Severity::Critical,
                            "meta_display_name_like",
                            format!("take identifier at {path} is not an opaque token"),
                        ));
                    }
                }
                "quality" => {
                    if !is_safe_token(s, 1, 24) {
                        findings.push((
                            Severity::Critical,
                            "meta_display_name_like",
                            format!("quality value at {path} is not a short token"),
                        ));
                    }
                }
                "quality_source" => {
                    if !is_safe_token(s, 1, 24) {
                        findings.push((
                            Severity::Critical,
                            "meta_display_name_like",
                            format!("quality_source at {path} is not a short token"),
                        ));
                    }
                }
                "convention" | "bridge_obs" => {
                    if s.len() > 60
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'_' || b == b'-' || b == b'.')
                    {
                        findings.push((
                            Severity::Critical,
                            "meta_display_name_like",
                            format!("unexpected free text at {path}"),
                        ));
                    }
                }
                _ => {
                    findings.push((
                        Severity::Warning,
                        "meta_unexpected_field",
                        format!("unexpected string value at {path}"),
                    ));
                }
            }
            // Heuristics applied to every string value regardless of key.
            let lower = s.to_ascii_lowercase();
            if lower.starts_with("pilot-") {
                findings.push((
                    Severity::Critical,
                    "meta_player_alias_like",
                    format!("player-alias-looking value at {path}"),
                ));
            }
            if looks_like_person_name(s) {
                findings.push((
                    Severity::Critical,
                    "meta_display_name_like",
                    format!("display-name-looking string at {path}"),
                ));
            }
        } else if !matches!(
            key,
            "v" | "schema"
                | "ticks"
                | "dropped"
                | "shards"
                | "write_errors"
                | "state_errors"
                | "tick_hz"
                | "eye_hz"
                | "vox16_hz"
                | "finalized"
                | "recovered"
                | "quality_source"
        ) && !val.is_null()
        {
            findings.push((
                Severity::Warning,
                "meta_unexpected_field",
                format!("unexpected value type at {path}"),
            ));
        }
    });
    for (sev, cat, detail) in findings {
        col.add(sev, cat, file, None, detail);
    }
}

fn scan_meta(col: &mut Collector, file: &str, text: &str) {
    for (i, line) in text.lines().enumerate() {
        for (cat, detail) in scan_text_patterns(line) {
            col.add(Severity::Critical, cat, file, Some(i as u64 + 1), detail);
        }
    }
    match serde_json::from_str::<Value>(strip_bom(text)) {
        Ok(v @ Value::Object(_)) => scan_meta_value(col, file, &v),
        _ => {
            for (i, line) in text.lines().enumerate() {
                for key in [
                    "name",
                    "display_name",
                    "player",
                    "note",
                    "notes",
                    "started",
                    "ended",
                    "session_id",
                    "world_id",
                    "task",
                    "goal_dir",
                ] {
                    if json_key_present(line, key) {
                        if let Some(cat) = meta_forbidden_category(key) {
                            col.add(
                                Severity::Critical,
                                cat,
                                file,
                                Some(i as u64 + 1),
                                format!("raw '\"{key}\"' key in take metadata"),
                            );
                        }
                    }
                }
            }
        }
    }
}

fn scan_manifest(col: &mut Collector, file: &str, text: &str) {
    for (i, line) in text.lines().enumerate() {
        for (cat, detail) in scan_text_patterns(line) {
            col.add(Severity::Critical, cat, file, Some(i as u64 + 1), detail);
        }
    }
    match serde_json::from_str::<Value>(strip_bom(text)) {
        Ok(v @ Value::Object(_)) => {
            let mut issues: Vec<String> = Vec::new();
            walk_keys(&v, "", &mut |path, key, _val| {
                // The collector's own declaration blocks legitimately list the
                // redacted field names as flags/arrays (`included.notes: false`,
                // `redactions.removed_row_fields: ["name", ...]`) and the file
                // list lives under `files[]`; those are not leaks.
                if matches!(path, "included" | "redactions" | "files")
                    || path.starts_with("included.")
                    || path.starts_with("redactions.")
                    || path.starts_with("files[")
                {
                    return;
                }
                if matches!(
                    key,
                    "name" | "note" | "notes" | "player" | "task" | "goal_dir" | "goal_dist" | "t"
                ) {
                    issues.push(format!("forbidden manifest key at {path}"));
                }
            });
            for detail in issues {
                col.add(
                    Severity::Critical,
                    "manifest_forbidden_field",
                    file,
                    None,
                    detail,
                );
            }
        }
        _ => {
            for (i, line) in text.lines().enumerate() {
                for key in ["name", "note", "task", "goal_dir", "t", "player"] {
                    if json_key_present(line, key) {
                        col.add(
                            Severity::Critical,
                            "manifest_forbidden_field",
                            file,
                            Some(i as u64 + 1),
                            format!("raw '\"{key}\"' key in manifest"),
                        );
                    }
                }
            }
        }
    }
}

/// Shards present in `work_dir/take` (numeric `*.jsonl`), sorted by number.
pub fn shard_paths(work_dir: &Path) -> Vec<(usize, String)> {
    let take = work_dir.join("take");
    let mut out: BTreeMap<usize, String> = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(&take) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if let Ok(n) = stem.parse::<usize>() {
                out.insert(n, name);
            }
        }
    }
    out.into_iter().collect()
}

/// Run the full leak scan over manifest, take/meta.json and every take shard.
pub fn scan_leaks(work_dir: &Path) -> LeakReport {
    let mut col = Collector::new();
    let mut scanned_files = 0usize;

    // manifest.json
    if let Ok(text) = read_capped_to_string(&work_dir.join(MANIFEST_NAME), MAX_MANIFEST_BYTES) {
        scan_manifest(&mut col, MANIFEST_NAME, &text);
        scanned_files += 1;
    }

    // take/meta.json
    if let Ok(text) = read_capped_to_string(&work_dir.join("take").join("meta.json"), MAX_META_BYTES) {
        scan_meta(&mut col, "take/meta.json", &text);
        scanned_files += 1;
    }

    // take shards, streamed line by line with a cap.
    let mut buf: Vec<u8> = Vec::new();
    for (_, name) in shard_paths(work_dir) {
        let file = format!("take/{name}");
        let Ok(f) = File::open(work_dir.join("take").join(&name)) else {
            continue;
        };
        scanned_files += 1;
        let mut reader = BufReader::new(f);
        let mut line_no = 0u64;
        loop {
            match read_line_capped(&mut reader, &mut buf, MAX_LINE_BYTES) {
                Ok(CappedLine::Eof) => break,
                Ok(CappedLine::TooLong) => {
                    line_no += 1;
                    // The validator already fails bundles with over-long lines.
                }
                Ok(CappedLine::Line) => {
                    line_no += 1;
                    let Ok(text) = std::str::from_utf8(&buf) else {
                        col.add(
                            Severity::Warning,
                            "non_utf8_row",
                            &file,
                            Some(line_no),
                            "line is not valid UTF-8",
                        );
                        continue;
                    };
                    let line = text.trim();
                    if line.is_empty() {
                        continue;
                    }
                    scan_row_line(&mut col, &file, line_no, line);
                }
                Err(_) => break,
            }
        }
    }

    let mut findings = col.findings;
    findings.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.line.cmp(&b.line))
            .then(a.category.cmp(&b.category))
    });
    LeakReport {
        scanned_files,
        critical_count: col.critical,
        warning_count: col.warning,
        findings,
        findings_dropped: col.dropped,
        clean: col.critical == 0,
    }
}

/// Convenience used by tests and GUI tooltips: worst severity first.
pub fn severity_label(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "CRITICAL",
        Severity::Warning => "WARN",
        Severity::Info => "INFO",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{self, FixtureSpec};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    fn leak_scan(files: &BTreeMap<String, Vec<u8>>) -> LeakReport {
        let dir = TempDir::new().unwrap();
        fixture::write_folder(files, dir.path()).unwrap();
        scan_leaks(dir.path())
    }

    fn good_files() -> BTreeMap<String, Vec<u8>> {
        fixture::build_files(&FixtureSpec::default()).unwrap()
    }

    fn categories(r: &LeakReport) -> Vec<String> {
        r.findings.iter().map(|f| f.category.clone()).collect()
    }

    #[test]
    fn clean_fixture_has_zero_findings_and_allowed_fields_are_ignored() {
        let files = good_files();
        let r = leak_scan(&files);
        assert_eq!(r.scanned_files, 4, "manifest + meta + 2 shards");
        assert!(r.findings.is_empty(), "{:?}", r.findings);
        assert_eq!(r.critical_count, 0);
        assert_eq!(r.warning_count, 0);
        assert!(r.clean);
        // The fixture legitimately contains view entity `name`, `wielded.name`,
        // `br_target.name`, manifest `included.notes`/`redactions`.
        let text = String::from_utf8(files["take/000001.jsonl"].clone()).unwrap();
        assert!(text.contains("\"name\":\"mobs:cow\"") || text.contains("\"name\":\"player\""));
        assert!(text.contains("included.notes") == false);
    }

    #[test]
    fn text_patterns_report_categories_without_raw_secrets() {
        let line = r#"{"x":"C:\\Users\\Alice\\AppData\\Roaming\\hidden.txt","y":"player:SecretHero","z":"/home/bob/x"}"#;
        let found = scan_text_patterns(line);
        let cats: Vec<&str> = found.iter().map(|(c, _)| *c).collect();
        assert!(cats.contains(&"windows_absolute_path"), "{cats:?}");
        assert!(cats.contains(&"windows_users_path"), "{cats:?}");
        assert!(cats.contains(&"windows_appdata_path"), "{cats:?}");
        assert!(cats.contains(&"player_entity_reference"), "{cats:?}");
        let joined = format!("{found:?}");
        assert!(!joined.contains("Alice"), "{joined}");
        assert!(!joined.contains("SecretHero"), "{joined}");
        assert!(!joined.contains("hidden.txt"), "{joined}");
        assert!(!joined.contains("bob"), "{joined}");
        assert!(scan_text_patterns("plain block telemetry mcl_core:stone").is_empty());
    }

    #[test]
    fn row_leak_categories_are_all_detected() {
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 2, |row| {
            row["name"] = serde_json::json!("Alice Example");
            row["note"] = serde_json::json!("secret note");
            row["task"] = serde_json::json!("mine");
            row["goal_dir"] = serde_json::json!("north");
            row["goal_dist"] = serde_json::json!(12);
            row["t"] = serde_json::json!(1700000000);
            row["quality"] = serde_json::json!("good");
            row["controls"]["name"] = serde_json::json!("nested");
            row["view"]["entities"][0]["guid"] = serde_json::json!("guid-secret");
        })
        .unwrap();
        let r = leak_scan(&files);
        let cats = categories(&r);
        for want in [
            "row_name_field",
            "row_note_field",
            "row_task_field",
            "row_goal_dir_field",
            "row_goal_dist_field",
            "wall_clock_t_field",
            "row_quality_field",
            "name_field_nested",
            "entity_guid_field",
        ] {
            assert!(cats.contains(&want.to_string()), "missing {want}: {cats:?}");
        }
        assert!(r.critical_count >= 9, "{}", r.critical_count);
        assert!(!r.clean);
        // Only categories and safe locations are reported.
        let dump = serde_json::to_string(&r.findings).unwrap();
        for secret in ["Alice Example", "secret note", "guid-secret", "north"] {
            assert!(!dump.contains(secret), "leaked {secret}: {dump}");
        }
        // Every finding points at take/000001.jsonl:2.
        assert!(r
            .findings
            .iter()
            .all(|f| f.file == "take/000001.jsonl" && f.line == Some(2)));
    }

    #[test]
    fn meta_leaks_alias_and_display_name_are_detected() {
        // Forbidden meta keys.
        let mut files = good_files();
        let mut meta: Value = serde_json::from_slice(&files["take/meta.json"]).unwrap();
        meta["player"] = serde_json::json!("pilot-alice");
        meta["quality_source"] = serde_json::json!("pilot-bob");
        meta["note"] = serde_json::json!("private");
        meta["session_id"] = serde_json::json!("sess-1");
        meta["started"] = serde_json::json!(1700000000u64);
        meta["task"] = serde_json::json!("explore");
        meta["mystery"] = serde_json::json!("Alice Smith");
        files.insert("take/meta.json".into(), serde_json::to_vec(&meta).unwrap());
        let r = leak_scan(&files);
        let cats = categories(&r);
        for want in [
            "meta_identity_field",
            "meta_note_field",
            "meta_session_field",
            "meta_wall_clock_field",
            "meta_task_field",
            "meta_display_name_like",
            "meta_player_alias_like",
        ] {
            assert!(cats.contains(&want.to_string()), "missing {want}: {cats:?}");
        }
        let dump = serde_json::to_string(&r.findings).unwrap();
        assert!(!dump.contains("pilot-alice"));
        assert!(!dump.contains("pilot-bob"));
        assert!(!dump.contains("Alice Smith"));
        assert!(!dump.contains("private"));

        // Unknown benign field is only a warning, not critical.
        let mut files = good_files();
        let mut meta: Value = serde_json::from_slice(&files["take/meta.json"]).unwrap();
        meta["custom_counter"] = serde_json::json!(4);
        files.insert("take/meta.json".into(), serde_json::to_vec(&meta).unwrap());
        let r = leak_scan(&files);
        assert_eq!(r.critical_count, 0, "{:?}", r.findings);
        assert_eq!(r.warning_count, 1);
        assert_eq!(r.findings[0].category, "meta_unexpected_field");
        assert!(r.clean);
    }

    #[test]
    fn manifest_forbidden_keys_and_embedded_paths_are_detected() {
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["contributor"]["name"] = serde_json::json!("Alice Example");
        m["collector"]["platform"] = serde_json::json!("C:\\Users\\Alice\\AppData\\Local\\thing");
        m["mods"]["player"] = serde_json::json!("x");
        fixture::set_manifest(&mut files, &m).unwrap();
        let r = leak_scan(&files);
        let cats = categories(&r);
        assert!(cats.iter().any(|c| c == "manifest_forbidden_field"), "{cats:?}");
        assert!(cats.iter().any(|c| c == "windows_users_path"), "{cats:?}");
        assert!(cats.iter().any(|c| c == "windows_appdata_path"), "{cats:?}");
        let dump = serde_json::to_string(&r.findings).unwrap();
        assert!(!dump.contains("Alice"));
        assert!(!dump.contains("thing"));

        // The collector-shaped declaration blocks do not trip the scanner:
        // `included.notes: false` / `included.display_name: false` and
        // `redactions.removed_row_fields` holding the field names are fine.
        let clean = leak_scan(&good_files());
        assert!(clean.clean && clean.findings.is_empty());
    }

    #[test]
    fn non_utf8_and_malformed_rows_do_not_panic() {
        let mut files = good_files();
        files.insert(
            "take/000001.jsonl".into(),
            b"not json \"name\": \"x\", \"note\": \"y\"\n".to_vec(),
        );
        files.insert("take/000002.jsonl".into(), vec![0xff, 0xfe, 0x0a]);
        let r = leak_scan(&files);
        // Malformed line falls back to raw key patterns.
        let cats = categories(&r);
        assert!(cats.contains(&"row_name_field".to_string()), "{cats:?}");
        assert!(cats.contains(&"row_note_field".to_string()), "{cats:?}");
        assert!(cats.contains(&"non_utf8_row".to_string()), "{cats:?}");
        let sev = severity_label(Severity::Critical);
        assert_eq!(sev, "CRITICAL");
    }
}
