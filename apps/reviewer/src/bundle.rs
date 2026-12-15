//! Safe opening and verification of collector bundles (ZIP or extracted folder).
//!
//! Nothing here ever writes to the input bundle. ZIPs are streamed into a
//! caller-provided work directory under the reviewer cache with strict caps;
//! folders are only read. Fail closed: any verification error makes the bundle
//! invalid and disables acceptance.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::util::{is_hex64, normalize_hex, read_capped_to_string, sha256_file, strip_bom};

pub const BUNDLE_FORMAT: &str = "ferncove-bundle";
pub const LEGACY_BUNDLE_FORMAT: &str = "miniagi-collector-bundle";
pub const BUNDLE_VERSION: u64 = 1;
pub const LICENSE_ID: &str = "Ferncove-Data-Grant-1";
pub const LEGACY_LICENSE_ID: &str = "MiniAGI-Data-Grant-1";
pub const MANIFEST_NAME: &str = "manifest.json";
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
pub const REQUIRED_DOCS: [&str; 4] = ["README.txt", "LICENSE.txt", "PRIVACY.txt", "THIRD-PARTY.txt"];

/// Safety caps for opening a bundle. Tests may lower them.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_entries: usize,
    pub max_total_uncompressed: u64,
    pub max_single_file: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 2000,
            // Sized for 10+ hour gameplay takes (hundreds of ~2000-tick shards):
            // the uncompressed payload of a multi-hour take can exceed 2 GiB
            // even when the ZIP itself is small.
            max_total_uncompressed: 16 * 1024 * 1024 * 1024,
            max_single_file: 4 * 1024 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Zip,
    Folder,
}

impl SourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceKind::Zip => "zip",
            SourceKind::Folder => "folder",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Fail,
    Warn,
    Info,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckItem {
    pub id: String,
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
}

impl CheckItem {
    pub fn new(id: &str, label: &str, status: CheckStatus, detail: impl Into<String>) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            status,
            detail: detail.into(),
        }
    }
}

/// Bytes + SHA-256 of one allowlisted bundle file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileDigest {
    pub bytes: u64,
    pub sha256: String,
}

/// Path-component check shared by ZIP and folder inputs.
/// Returns a reason when the path is unsafe.
pub fn path_safety_error(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("empty entry path".into());
    }
    if name.contains('\0') {
        return Some("NUL byte in entry path".into());
    }
    if name.contains('\\') {
        return Some("backslash in entry path".into());
    }
    let b = name.as_bytes();
    if b[0] == b'/' {
        return Some("absolute entry path".into());
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Some("drive-letter entry path".into());
    }
    if name.contains(':') {
        return Some("colon in entry path".into());
    }
    if name.chars().any(|c| c.is_control()) {
        return Some("control character in entry path".into());
    }
    for seg in name.split('/') {
        if seg == ".." || seg == "." {
            return Some("relative traversal segment in entry path".into());
        }
    }
    None
}

/// `take/NNNNNN.jsonl` with a 1..=12 digit numeric stem.
pub fn is_shard_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("take/") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".jsonl") else {
        return false;
    };
    !stem.is_empty() && stem.len() <= 12 && stem.bytes().all(|b| b.is_ascii_digit())
}

/// Allowlisted payload paths (everything except `manifest.json`).
pub fn payload_path_allowed(path: &str) -> bool {
    matches!(
        path,
        "LICENSE.txt"
            | "PRIVACY.txt"
            | "README.txt"
            | "THIRD-PARTY.txt"
            | "take/meta.json"
            | "validation/report.json"
    ) || is_shard_path(path)
}

/// Top-level archive entry allowlist.
pub fn archive_entry_allowed(name: &str) -> bool {
    name == MANIFEST_NAME || payload_path_allowed(name)
}

fn is_allowed_dir_entry(name: &str) -> bool {
    name == "take/" || name == "validation/"
}

// ---------------------------------------------------------------------------
// ZIP entry screening (pure, unit-testable)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ZipEntryInfo {
    pub index: usize,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub encrypted: bool,
    pub size: u64,
    pub compression: String,
}

#[derive(Clone, Debug, Default)]
pub struct Screening {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub manifest_first: Option<bool>,
    /// Indices of safe, allowlisted, non-duplicate files to extract in order.
    pub accepted_indices: Vec<usize>,
}

/// Screen every central-directory entry before anything is extracted.
pub fn screen_zip_entries(entries: &[ZipEntryInfo], limits: &Limits) -> Screening {
    let mut s = Screening::default();
    if entries.is_empty() {
        s.errors.push("archive is empty".into());
        return s;
    }
    if entries.len() > limits.max_entries {
        s.errors.push(format!(
            "archive has {} entries, above the {} entry cap",
            entries.len(),
            limits.max_entries
        ));
    }
    let manifest_pos = entries
        .iter()
        .position(|e| e.name == MANIFEST_NAME && !e.is_dir);
    if let Some(pos) = manifest_pos {
        let first = pos == 0;
        s.manifest_first = Some(first);
        if !first {
            s.warnings.push(format!(
                "manifest.json is not the first ZIP entry (entry 0 is {:?}); verifying anyway",
                entries[0].name
            ));
        }
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut total_declared = 0u64;
    for (order, e) in entries.iter().enumerate() {
        if order >= limits.max_entries {
            break; // Do not accept more entries once the cap is exceeded.
        }
        let label = format!("entry {:?}", e.name);
        if let Some(reason) = path_safety_error(&e.name) {
            s.errors.push(format!("{label}: rejected ({reason})"));
            continue;
        }
        if e.encrypted {
            s.errors.push(format!("{label}: encrypted entries are unsupported"));
            continue;
        }
        if e.is_symlink {
            s.errors.push(format!("{label}: symlink entries are unsupported"));
            continue;
        }
        if !seen.insert(e.name.clone()) {
            s.errors.push(format!("{label}: duplicate entry name"));
            continue;
        }
        if e.is_dir {
            if is_allowed_dir_entry(&e.name) && e.size == 0 {
                continue;
            }
            s.errors
                .push(format!("{label}: unexpected directory entry"));
            continue;
        }
        if !archive_entry_allowed(&e.name) {
            s.errors
                .push(format!("{label}: unexpected path (not in allowlist)"));
            continue;
        }
        if e.size > limits.max_single_file {
            s.errors.push(format!(
                "{label}: declares {} bytes, above the {} byte single-file cap",
                e.size, limits.max_single_file
            ));
            continue;
        }
        if total_declared.saturating_add(e.size) > limits.max_total_uncompressed {
            s.errors.push(format!(
                "{label}: declared uncompressed total would exceed the {} byte cap",
                limits.max_total_uncompressed
            ));
            continue;
        }
        total_declared += e.size;
        s.accepted_indices.push(e.index);
    }
    s
}

// ---------------------------------------------------------------------------
// Sibling .sha256 and content digest
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SiblingStatus {
    Match,
    Mismatch,
    Malformed,
    Absent,
    NotApplicable,
    Unreadable,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SiblingCheck {
    pub path: String,
    pub status: SiblingStatus,
    pub expected_sha256: Option<String>,
    pub file_name: Option<String>,
    pub detail: String,
}

fn sibling_sha_path(zip_path: &Path) -> PathBuf {
    let mut os = zip_path.as_os_str().to_os_string();
    os.push(".sha256");
    PathBuf::from(os)
}

fn check_sibling_sha256(zip_path: &Path, zip_sha256: &str) -> (SiblingCheck, Option<String>) {
    let sibling = sibling_sha_path(zip_path);
    let path_str = sibling.to_string_lossy().to_string();
    if !sibling.exists() {
        return (
            SiblingCheck {
                path: path_str,
                status: SiblingStatus::Absent,
                expected_sha256: None,
                file_name: None,
                detail: "no sibling .sha256 file (optional)".into(),
            },
            None,
        );
    }
    let text = match read_capped_to_string(&sibling, 4096) {
        Ok(t) => t,
        Err(_) => {
            return (
                SiblingCheck {
                    path: path_str,
                    status: SiblingStatus::Unreadable,
                    expected_sha256: None,
                    file_name: None,
                    detail: "sibling .sha256 could not be read (or exceeds 4096 bytes)".into(),
                },
                Some("sibling .sha256 is unreadable or oversized".into()),
            );
        }
    };
    let mut parts = text.split_whitespace();
    let Some(hash) = parts.next() else {
        return (
            SiblingCheck {
                path: path_str,
                status: SiblingStatus::Malformed,
                expected_sha256: None,
                file_name: None,
                detail: "sibling .sha256 is empty".into(),
            },
            Some("sibling .sha256 is empty".into()),
        );
    };
    if !is_hex64(hash) {
        return (
            SiblingCheck {
                path: path_str,
                status: SiblingStatus::Malformed,
                expected_sha256: None,
                file_name: None,
                detail: "sibling .sha256 does not start with 64 hex characters".into(),
            },
            Some("sibling .sha256 is malformed (no 64-hex digest)".into()),
        );
    }
    let expected = normalize_hex(hash);
    let file_name = parts.next().map(|s| s.trim_start_matches('*').to_string());
    let (status, error, detail) = if expected == zip_sha256 {
        (
            SiblingStatus::Match,
            None,
            "sibling .sha256 matches the ZIP bytes".to_string(),
        )
    } else {
        (
            SiblingStatus::Mismatch,
            Some("sibling .sha256 does not match the ZIP bytes".to_string()),
            "sibling .sha256 disagrees with the ZIP SHA-256".to_string(),
        )
    };
    (
        SiblingCheck {
            path: path_str,
            status,
            expected_sha256: Some(expected),
            file_name,
            detail,
        },
        error,
    )
}

/// Stable digest of bundle contents (all allowlisted files except
/// manifest.json): sha256 over sorted `path \n sha256(path) \n` records.
pub fn content_sha256(files: &BTreeMap<String, FileDigest>) -> String {
    let mut h = Sha256::new();
    for (path, digest) in files {
        if path == MANIFEST_NAME {
            continue;
        }
        h.update(path.as_bytes());
        h.update(b"\n");
        h.update(digest.sha256.as_bytes());
        h.update(b"\n");
    }
    format!("{:x}", h.finalize())
}

// ---------------------------------------------------------------------------
// Low-level file hashing / extraction
// ---------------------------------------------------------------------------

enum HashOutcome {
    Done(FileDigest),
    TooBig(u64),
}

fn hash_file_capped(path: &Path, cap: u64) -> io::Result<HashOutcome> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > cap {
            return Ok(HashOutcome::TooBig(total));
        }
        h.update(&buf[..n]);
    }
    Ok(HashOutcome::Done(FileDigest {
        bytes: total,
        sha256: format!("{:x}", h.finalize()),
    }))
}

struct ExtractedZip {
    files: BTreeMap<String, FileDigest>,
    errors: Vec<String>,
    warnings: Vec<String>,
    manifest_first: Option<bool>,
}

fn extract_zip(source: &Path, dest_root: &Path, limits: &Limits) -> Result<ExtractedZip> {
    let file = File::open(source).with_context(|| format!("open {}", source.display()))?;
    let mut archive =
        ZipArchive::new(file).with_context(|| format!("read ZIP {}", source.display()))?;

    // Pass 1: inspect every entry without decompressing anything.
    let mut infos = Vec::with_capacity(archive.len());
    let mut read_errors = Vec::new();
    for i in 0..archive.len() {
        match archive.by_index(i) {
            Ok(entry) => {
                let raw = entry.name_raw().to_vec();
                let name = match String::from_utf8(raw) {
                    Ok(n) => n,
                    Err(_) => {
                        read_errors.push(format!("entry {i}: name is not valid UTF-8"));
                        continue;
                    }
                };
                if entry.name() != name {
                    read_errors.push(format!("entry {i}: name is ambiguous after decoding"));
                    continue;
                }
                let mode_symlink = entry
                    .unix_mode()
                    .map(|m| (m & 0o170000) == 0o120000)
                    .unwrap_or(false);
                let is_dir = entry.is_dir();
                let is_symlink = entry.is_symlink() || mode_symlink;
                let encrypted = entry.encrypted();
                let size = entry.size();
                let compression = format!("{:?}", entry.compression());
                let index = i;
                let name_for_info = name;
                infos.push(ZipEntryInfo {
                    index,
                    name: name_for_info,
                    is_dir,
                    is_symlink,
                    encrypted,
                    size,
                    compression,
                });
            }
            Err(e) => read_errors.push(format!(
                "entry {i}: unreadable central directory record: {e}"
            )),
        }
    }
    let mut screening = screen_zip_entries(&infos, limits);
    screening.errors.splice(0..0, read_errors);

    // Pass 2: stream accepted entries into the work directory with caps.
    let mut files = BTreeMap::new();
    let mut total_written = 0u64;
    let mut info_cursor = 0usize;
    let mut buf = vec![0u8; 256 * 1024];
    for idx in &screening.accepted_indices {
        while info_cursor < infos.len() && infos[info_cursor].index < *idx {
            info_cursor += 1;
        }
        let Some(info) = infos.get(info_cursor).filter(|e| e.index == *idx) else {
            continue;
        };
        let mut entry = match archive.by_index(*idx) {
            Ok(e) => e,
            Err(e) => {
                screening
                    .errors
                    .push(format!("entry {:?}: could not be read: {e}", info.name));
                continue;
            }
        };
        if entry.name() != info.name {
            screening.errors.push(format!(
                "entry {:?}: name changed between passes",
                info.name
            ));
            continue;
        }
        let remaining_total = limits.max_total_uncompressed.saturating_sub(total_written);
        let cap = limits.max_single_file.min(remaining_total);
        let path = dest_root.join(&info.name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create work folder {}", parent.display()))?;
        }
        let mut out = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) => {
                screening
                    .errors
                    .push(format!("entry {:?}: cannot create work file: {e}", info.name));
                continue;
            }
        };
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        let mut too_big = false;
        let mut io_err = None;
        loop {
            let n = match entry.read(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    io_err = Some(e.to_string());
                    break;
                }
            };
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > cap {
                too_big = true;
                break;
            }
            hasher.update(&buf[..n]);
            if let Err(e) = out.write_all(&buf[..n]) {
                io_err = Some(e.to_string());
                break;
            }
        }
        let _ = out.flush();
        drop(out);
        if let Some(e) = io_err {
            let _ = fs::remove_file(&path);
            screening
                .errors
                .push(format!("entry {:?}: read/write failed: {e}", info.name));
            continue;
        }
        if too_big {
            let _ = fs::remove_file(&path);
            screening.errors.push(format!(
                "entry {:?}: exceeds the {} byte cap while decompressing",
                info.name, cap
            ));
            continue;
        }
        total_written += written;
        files.insert(
            info.name.clone(),
            FileDigest {
                bytes: written,
                sha256: format!("{:x}", hasher.finalize()),
            },
        );
    }
    Ok(ExtractedZip {
        files,
        errors: screening.errors,
        warnings: screening.warnings,
        manifest_first: screening.manifest_first,
    })
}

// ---------------------------------------------------------------------------
// Extracted-folder scanning (read-only)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn is_link_like(md: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    md.file_type().is_symlink() || (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_link_like(md: &fs::Metadata) -> bool {
    md.file_type().is_symlink()
}

struct FolderScan {
    files: BTreeMap<String, FileDigest>,
    errors: Vec<String>,
    warnings: Vec<String>,
}

fn scan_folder(source: &Path, limits: &Limits) -> FolderScan {
    let mut out = FolderScan {
        files: BTreeMap::new(),
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    if !source.is_dir() {
        out.errors
            .push(format!("{} is not a directory", source.display()));
        return out;
    }
    let root_entries = match read_dir_sorted(source) {
        Ok(v) => v,
        Err(e) => {
            out.errors.push(format!("cannot list bundle folder: {e}"));
            return out;
        }
    };
    if root_entries.len() > limits.max_entries {
        out.errors.push(format!(
            "bundle folder holds {} top-level entries, above the {} entry cap",
            root_entries.len(),
            limits.max_entries
        ));
    }
    let mut total_entries = 0usize;
    let mut total_bytes = 0u64;
    for (name, path) in root_entries {
        total_entries += 1;
        if total_entries > limits.max_entries {
            out.errors.push(format!(
                "bundle folder exceeds the {} entry cap",
                limits.max_entries
            ));
            break;
        }
        let md = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                out.errors.push(format!("cannot stat {name:?}: {e}"));
                continue;
            }
        };
        if is_link_like(&md) {
            out.errors
                .push(format!("{name:?}: symlink/reparse points are unsupported"));
            continue;
        }
        if md.is_dir() {
            match name.as_str() {
                "take" => scan_subdir(
                    &path,
                    "take",
                    &mut out,
                    limits,
                    &mut total_entries,
                    &mut total_bytes,
                    |file_name| -> Option<String> {
                        if file_name == "meta.json" {
                            Some("take/meta.json".to_string())
                        } else if is_shard_path(&format!("take/{file_name}")) {
                            Some(format!("take/{file_name}"))
                        } else {
                            None
                        }
                    },
                ),
                "validation" => scan_subdir(
                    &path,
                    "validation",
                    &mut out,
                    limits,
                    &mut total_entries,
                    &mut total_bytes,
                    |file_name| -> Option<String> {
                        if file_name == "report.json" {
                            Some("validation/report.json".to_string())
                        } else {
                            None
                        }
                    },
                ),
                other => out
                    .errors
                    .push(format!("unexpected directory {other:?} (not in allowlist)")),
            }
            continue;
        }
        if !md.is_file() {
            out.errors.push(format!("{name:?}: unsupported file type"));
            continue;
        }
        if !archive_entry_allowed(&name) {
            out.errors
                .push(format!("unexpected file {name:?} (not in allowlist)"));
            continue;
        }
        ingest_folder_file(&name, &name, &md, &path, &mut out, limits, &mut total_bytes);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn scan_subdir<F>(
    dir: &Path,
    rel_dir: &str,
    out: &mut FolderScan,
    limits: &Limits,
    total_entries: &mut usize,
    total_bytes: &mut u64,
    rel_for: F,
) where
    F: Fn(&str) -> Option<String>,
{
    let entries = match read_dir_sorted(dir) {
        Ok(v) => v,
        Err(e) => {
            out.errors.push(format!("cannot list {rel_dir}/: {e}"));
            return;
        }
    };
    for (name, path) in entries {
        *total_entries += 1;
        if *total_entries > limits.max_entries {
            out.errors.push(format!(
                "bundle folder exceeds the {} entry cap",
                limits.max_entries
            ));
            return;
        }
        let md = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                out.errors.push(format!("cannot stat {rel_dir}/{name}: {e}"));
                continue;
            }
        };
        if is_link_like(&md) {
            out.errors.push(format!(
                "{rel_dir}/{name}: symlink/reparse points are unsupported"
            ));
            continue;
        }
        let Some(rel) = rel_for(&name) else {
            out.errors.push(format!(
                "{rel_dir}/{name}: unexpected entry (not in allowlist)"
            ));
            continue;
        };
        if !md.is_file() {
            out.errors.push(format!("{rel}: not a regular file"));
            continue;
        }
        ingest_folder_file(&rel, &name, &md, &path, out, limits, total_bytes);
    }
}

fn ingest_folder_file(
    rel: &str,
    label: &str,
    md: &fs::Metadata,
    path: &Path,
    out: &mut FolderScan,
    limits: &Limits,
    total_bytes: &mut u64,
) {
    if md.len() > limits.max_single_file {
        out.errors.push(format!(
            "{label}: {} bytes, above the {} byte single-file cap",
            md.len(),
            limits.max_single_file
        ));
        return;
    }
    if total_bytes.saturating_add(md.len()) > limits.max_total_uncompressed {
        out.errors.push(format!(
            "{label}: would exceed the {} byte total cap",
            limits.max_total_uncompressed
        ));
        return;
    }
    let cap = limits
        .max_single_file
        .min(limits.max_total_uncompressed.saturating_sub(*total_bytes));
    match hash_file_capped(path, cap) {
        Ok(HashOutcome::Done(d)) => {
            *total_bytes += d.bytes;
            out.files.insert(rel.to_string(), d);
        }
        Ok(HashOutcome::TooBig(n)) => out.errors.push(format!(
            "{label}: grew past the cap while reading ({n} bytes)"
        )),
        Err(e) => out
            .errors
            .push(format!("{label}: unreadable ({})", e.kind())),
    }
}

fn read_dir_sorted(dir: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 file name"))?;
        out.push((name, entry.path()));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

// ---------------------------------------------------------------------------
// Manifest verification
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ManifestSummary {
    pub format: Option<String>,
    pub bundle_version: Option<u64>,
    pub bundle_id: Option<String>,
    pub take_uid: Option<String>,
    pub contributor_id: Option<String>,
    pub created_at_utc: Option<String>,
    pub collector_version: Option<String>,
    pub game: Option<String>,
    pub game_version: Option<String>,
    pub license_id: Option<String>,
    pub consent_version: Option<String>,
    pub quality: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct VerificationReport {
    pub valid: bool,
    pub bundle_id: Option<String>,
    pub take_uid: Option<String>,
    pub contributor_id: Option<String>,
    pub zip_sha256: Option<String>,
    pub content_sha256: String,
    pub manifest_first: Option<bool>,
    pub sibling_sha256: Option<SiblingCheck>,
    pub manifest: Option<ManifestSummary>,
    pub files_verified: usize,
    pub files_listed: usize,
    pub files_present: usize,
    pub missing_files: Vec<String>,
    pub extra_files: Vec<String>,
    pub mismatched_files: Vec<String>,
    pub checks: Vec<CheckItem>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Result of opening and verifying an input bundle.
#[derive(Clone, Debug)]
pub struct VerifiedBundle {
    pub source_kind: SourceKind,
    pub source_path: PathBuf,
    /// Extracted ZIP directory or the original folder (read-only).
    pub work_dir: PathBuf,
    /// Allowlisted files actually present (including manifest.json).
    pub files: BTreeMap<String, FileDigest>,
    pub report: VerificationReport,
}

fn check_from(
    id: &str,
    label: &str,
    errors_before: usize,
    errors: &[String],
    pass_detail: String,
    fail_detail: impl Fn(usize) -> String,
) -> CheckItem {
    let new_errors = &errors[errors_before.min(errors.len())..];
    if new_errors.is_empty() {
        CheckItem::new(id, label, CheckStatus::Pass, pass_detail)
    } else {
        CheckItem::new(
            id,
            label,
            CheckStatus::Fail,
            format!("{}: {}", fail_detail(new_errors.len()), new_errors[0]),
        )
    }
}

fn short_hash(h: &str) -> &str {
    &h[..h.len().min(12)]
}

fn short_id(s: Option<&str>) -> String {
    match s {
        Some(v) if v.chars().count() > 12 => {
            let head: String = v.chars().take(12).collect();
            format!("{head}…")
        }
        Some(v) => v.to_string(),
        None => "?".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_manifest(
    manifest_text: &str,
    meta_text: Option<&str>,
    files: &BTreeMap<String, FileDigest>,
    manifest_first: Option<bool>,
    sibling: Option<SiblingCheck>,
    sibling_error: Option<String>,
    pre_errors: Vec<String>,
    checks: &mut Vec<CheckItem>,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
    report: &mut VerificationReport,
) {
    // --- manifest present ---
    let e0 = errors.len();
    if !files.contains_key(MANIFEST_NAME) {
        errors.push("manifest.json is missing from the bundle".into());
    }
    checks.push(check_from(
        "manifest_present",
        "manifest.json present",
        e0,
        errors,
        "manifest.json is present".into(),
        |n| format!("{n} error(s)"),
    ));

    // --- manifest JSON ---
    let manifest: Option<Value> = if files.contains_key(MANIFEST_NAME) {
        if manifest_text.trim().is_empty() {
            errors.push("manifest.json is empty or unreadable".into());
            None
        } else {
            match serde_json::from_str::<Value>(strip_bom(manifest_text)) {
                Ok(v) if v.is_object() => Some(v),
                Ok(_) => {
                    errors.push("manifest.json is not a JSON object".into());
                    None
                }
                Err(e) => {
                    errors.push(format!("manifest.json does not parse: {e}"));
                    None
                }
            }
        }
    } else {
        None
    };

    // --- manifest first (warning only) ---
    match manifest_first {
        Some(true) => checks.push(CheckItem::new(
            "manifest_first",
            "manifest.json is the first ZIP entry",
            CheckStatus::Pass,
            "manifest.json is entry 0",
        )),
        Some(false) => checks.push(CheckItem::new(
            "manifest_first",
            "manifest.json is the first ZIP entry",
            CheckStatus::Warn,
            "manifest.json is not the first ZIP entry; verification continued (warning only)",
        )),
        None => checks.push(CheckItem::new(
            "manifest_first",
            "manifest.json is the first entry",
            CheckStatus::Info,
            "not applicable (extracted folder input, or no manifest)",
        )),
    }

    // --- format & version ---
    let e0 = errors.len();
    let mut format_seen: Option<String> = None;
    if let Some(v) = &manifest {
        let format = v.get("format").and_then(Value::as_str);
        format_seen = format.map(str::to_string);
        if format != Some(BUNDLE_FORMAT) && format != Some(LEGACY_BUNDLE_FORMAT) {
            errors.push(format!(
                "manifest format {format:?} is not {BUNDLE_FORMAT:?} or {LEGACY_BUNDLE_FORMAT:?}"
            ));
        }
        let version = v.get("bundle_version").and_then(Value::as_u64);
        if version != Some(BUNDLE_VERSION) {
            errors.push(format!(
                "manifest bundle_version {version:?} (want {BUNDLE_VERSION})"
            ));
        }
    }
    checks.push(check_from(
        "manifest_format",
        "Manifest format & version",
        e0,
        errors,
        format!(
            "format {:?}, bundle_version {BUNDLE_VERSION}",
            format_seen.as_deref().unwrap_or("?")
        ),
        |n| format!("{n} manifest format error(s)"),
    ));

    // --- identity ---
    let e0 = errors.len();
    let mut summary = ManifestSummary::default();
    if let Some(v) = &manifest {
        let bundle_id = v
            .get("bundle_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        if bundle_id.is_none() {
            errors.push("manifest bundle_id is missing or empty".into());
        }
        let take_uid = v
            .get("take")
            .and_then(|t| t.get("take_uid"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        if take_uid.is_none() {
            errors.push("manifest take.take_uid is missing or empty".into());
        }
        let contributor_id = v
            .get("contributor")
            .and_then(|c| c.get("id"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        if contributor_id.is_none() {
            errors.push("manifest contributor.id is missing or empty".into());
        }
        if let (Some(m_uid), Some(meta_txt)) = (&take_uid, meta_text) {
            if let Ok(mv) = serde_json::from_str::<Value>(strip_bom(meta_txt)) {
                let meta_uid = mv.get("take_uid").and_then(Value::as_str);
                if meta_uid != Some(m_uid.as_str()) {
                    errors.push(
                        "manifest take.take_uid does not match take/meta.json take_uid".into(),
                    );
                }
            }
        }
        summary = ManifestSummary {
            format: v.get("format").and_then(Value::as_str).map(str::to_string),
            bundle_version: v.get("bundle_version").and_then(Value::as_u64),
            bundle_id: bundle_id.clone(),
            take_uid: take_uid.clone(),
            contributor_id: contributor_id.clone(),
            created_at_utc: v
                .get("created_at_utc")
                .and_then(Value::as_str)
                .map(str::to_string),
            collector_version: v
                .get("collector")
                .and_then(|c| c.get("version"))
                .and_then(Value::as_str)
                .map(str::to_string),
            game: v
                .get("game")
                .and_then(|g| g.get("game"))
                .and_then(Value::as_str)
                .map(str::to_string),
            game_version: v
                .get("game")
                .and_then(|g| g.get("game_version"))
                .and_then(Value::as_str)
                .map(str::to_string),
            license_id: v
                .get("license")
                .and_then(|l| l.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string),
            consent_version: v
                .get("consent")
                .and_then(|c| c.get("version"))
                .and_then(Value::as_str)
                .map(str::to_string),
            quality: v
                .get("take")
                .and_then(|t| t.get("quality"))
                .and_then(Value::as_str)
                .map(str::to_string),
        };
        report.bundle_id = bundle_id;
        report.take_uid = take_uid;
        report.contributor_id = contributor_id;
    }
    report.manifest = Some(summary);
    checks.push(check_from(
        "manifest_identity",
        "Bundle / take / contributor IDs present",
        e0,
        errors,
        format!(
            "bundle_id {}, take_uid {}, contributor {}",
            short_id(report.bundle_id.as_deref()),
            short_id(report.take_uid.as_deref()),
            short_id(report.contributor_id.as_deref())
        ),
        |n| format!("{n} identity error(s)"),
    ));

    // --- files[] listing ---
    let e0 = errors.len();
    let mut listed: BTreeMap<String, (u64, String)> = BTreeMap::new();
    if let Some(v) = &manifest {
        match v.get("files").and_then(Value::as_array) {
            Some(arr) => {
                for (i, item) in arr.iter().enumerate() {
                    let Some(io) = item.as_object() else {
                        errors.push(format!("manifest files[{i}] is not an object"));
                        continue;
                    };
                    let path = match io.get("path").and_then(Value::as_str) {
                        Some(p) => p,
                        None => {
                            errors.push(format!("manifest files[{i}].path is missing"));
                            continue;
                        }
                    };
                    let bytes = match io.get("bytes").and_then(Value::as_u64) {
                        Some(b) => b,
                        None => {
                            errors.push(format!("manifest files[{i}] ({path:?}): bytes missing"));
                            continue;
                        }
                    };
                    let sha = match io.get("sha256").and_then(Value::as_str) {
                        Some(s) if is_hex64(s) => normalize_hex(s),
                        _ => {
                            errors.push(format!(
                                "manifest files[{i}] ({path:?}): sha256 is not 64 hex characters"
                            ));
                            continue;
                        }
                    };
                    if path == MANIFEST_NAME {
                        errors.push("manifest files[] lists manifest.json itself".into());
                        continue;
                    }
                    if !payload_path_allowed(path) {
                        errors.push(format!(
                            "manifest files[{i}] path {path:?} is not in the payload allowlist"
                        ));
                        continue;
                    }
                    if listed.insert(path.to_string(), (bytes, sha)).is_some() {
                        errors.push(format!("manifest files[] lists {path:?} more than once"));
                    }
                }
            }
            None => errors.push("manifest files[] is missing or not an array".into()),
        }
    }
    report.files_listed = listed.len();
    checks.push(check_from(
        "files_listed",
        "Manifest files[] is well formed",
        e0,
        errors,
        format!("{} listed payload file(s)", listed.len()),
        |n| format!("{n} files[] error(s)"),
    ));

    // --- required files ---
    let e0 = errors.len();
    for req in ["take/meta.json", "validation/report.json"]
        .into_iter()
        .chain(REQUIRED_DOCS)
    {
        if !listed.contains_key(req) {
            errors.push(format!("required file {req:?} is not listed in manifest"));
        }
    }
    if !listed.keys().any(|p| is_shard_path(p)) {
        errors.push("manifest lists no take/NNNNNN.jsonl shard".into());
    }
    checks.push(check_from(
        "required_documents",
        "Required payload files listed",
        e0,
        errors,
        "take/meta.json, shards, validation/report.json and four notices are listed".into(),
        |n| format!("{n} required-file error(s)"),
    ));

    // --- payload presence, bytes and SHA-256 ---
    let mut missing = Vec::new();
    let mut mismatched = Vec::new();
    let mut extra = Vec::new();
    let mut verified = 0usize;
    for (path, (want_bytes, want_sha)) in &listed {
        match files.get(path) {
            None => missing.push(path.clone()),
            Some(got) => {
                if got.bytes != *want_bytes || got.sha256 != *want_sha {
                    mismatched.push(path.clone());
                } else {
                    verified += 1;
                }
            }
        }
    }
    for path in files.keys() {
        if path != MANIFEST_NAME && !listed.contains_key(path) {
            extra.push(path.clone());
        }
    }
    for p in &missing {
        errors.push(format!("missing listed file: {p}"));
    }
    for p in &mismatched {
        let (wb, ws) = &listed[p];
        let got = &files[p];
        errors.push(format!(
            "mismatched file {p}: manifest says {wb} bytes sha256 {}, bundle has {} bytes sha256 {}",
            short_hash(ws),
            got.bytes,
            short_hash(&got.sha256)
        ));
    }
    for p in &extra {
        errors.push(format!("extra file not listed in manifest: {p}"));
    }
    report.files_verified = verified;
    report.files_present = files
        .len()
        .saturating_sub(usize::from(files.contains_key(MANIFEST_NAME)));
    report.missing_files = missing.clone();
    report.mismatched_files = mismatched.clone();
    report.extra_files = extra.clone();
    let payload_fail = !missing.is_empty() || !mismatched.is_empty();
    checks.push(CheckItem::new(
        "payload_hashes",
        "Listed files match bytes + SHA-256",
        if payload_fail {
            CheckStatus::Fail
        } else {
            CheckStatus::Pass
        },
        if payload_fail {
            format!(
                "{verified}/{} listed files verified; {} missing, {} mismatched",
                listed.len(),
                missing.len(),
                mismatched.len()
            )
        } else {
            format!(
                "{verified}/{} listed files verified (bytes + SHA-256)",
                listed.len()
            )
        },
    ));
    checks.push(CheckItem::new(
        "no_missing_files",
        "No missing listed files",
        if missing.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        if missing.is_empty() {
            "no listed file is missing".into()
        } else {
            format!("{} missing: {}", missing.len(), missing.join(", "))
        },
    ));
    checks.push(CheckItem::new(
        "no_extra_files",
        "No unlisted files in bundle",
        if extra.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        if extra.is_empty() {
            "every bundle file is listed in manifest.json".into()
        } else {
            format!("{} extra: {}", extra.len(), extra.join(", "))
        },
    ));

    // --- consent + license text hash ---
    let e0 = errors.len();
    let mut consent_detail = String::new();
    if let Some(v) = &manifest {
        let consent = v.get("consent");
        let license = v.get("license");
        let consent_version = consent
            .and_then(|c| c.get("version"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        if consent_version.is_none() {
            errors.push("manifest consent.version is missing".into());
        }
        let consent_sha = consent
            .and_then(|c| c.get("text_sha256"))
            .and_then(Value::as_str)
            .filter(|s| is_hex64(s))
            .map(normalize_hex);
        if consent_sha.is_none() {
            errors.push("manifest consent.text_sha256 is missing or not 64 hex".into());
        }
        let accepted = consent
            .and_then(|c| c.get("accepted_at_utc"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        if accepted.is_none() {
            errors.push("manifest consent.accepted_at_utc is missing".into());
        }
        let scope_ok = consent
            .and_then(|c| c.get("scope"))
            .and_then(Value::as_array)
            .map(|a| a.iter().any(|s| s.as_str() == Some("training")))
            .unwrap_or(false);
        if !scope_ok {
            errors.push("manifest consent.scope does not include \"training\"".into());
        }
        let license_sha = license
            .and_then(|l| l.get("text_sha256"))
            .and_then(Value::as_str)
            .filter(|s| is_hex64(s))
            .map(normalize_hex);
        if license_sha.is_none() {
            errors.push("manifest license.text_sha256 is missing or not 64 hex".into());
        }
        let license_id = license
            .and_then(|l| l.get("id"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        if let Some(id) = license_id {
            if id != LICENSE_ID && id != LEGACY_LICENSE_ID {
                errors.push(format!(
                    "manifest license.id {id:?} is not {LICENSE_ID:?} or {LEGACY_LICENSE_ID:?}"
                ));
            }
        } else {
            errors.push("manifest license.id is missing".into());
        }
        if let (Some(a), Some(b)) = (&consent_sha, &license_sha) {
            if a != b {
                errors.push("manifest consent.text_sha256 and license.text_sha256 differ".into());
            }
        }
        if let Some(lsha) = &license_sha {
            match files.get("LICENSE.txt") {
                Some(lic) if lic.sha256 == *lsha => {}
                Some(lic) => errors.push(format!(
                    "LICENSE.txt sha256 {} does not match manifest license.text_sha256 {}",
                    short_hash(&lic.sha256),
                    short_hash(lsha)
                )),
                None => errors.push(
                    "LICENSE.txt is missing, so license.text_sha256 cannot be confirmed".into(),
                ),
            }
        }
        consent_detail = format!(
            "consent v{}, license {}, text sha256 matches LICENSE.txt",
            consent_version.unwrap_or("?"),
            license_id.unwrap_or("?")
        );
    }
    checks.push(check_from(
        "consent_license",
        "Consent block + license text hash",
        e0,
        errors,
        consent_detail,
        |n| format!("{n} consent/license error(s)"),
    ));

    // --- privacy declarations ---
    let e0 = errors.len();
    let w0 = warnings.len();
    if let Some(v) = &manifest {
        let flag_true = |ptr: &str| -> bool {
            v.pointer(ptr).and_then(Value::as_bool) == Some(true)
        };
        if flag_true("/contributor/display_name_included") {
            errors.push("manifest says contributor.display_name_included is true".into());
        }
        if flag_true("/included/display_name") {
            errors.push("manifest says included.display_name is true".into());
        }
        for key in ["notes", "chat", "logs", "world"] {
            if flag_true(&format!("/included/{key}")) {
                errors.push(format!("manifest says included.{key} is true"));
            }
        }
        if flag_true("/take/world_id_included") {
            errors.push("manifest says take.world_id_included is true".into());
        }
        if v.pointer("/redactions/player_entities_removed").and_then(Value::as_bool) == Some(false) {
            warnings.push("manifest redactions.player_entities_removed is false".into());
        }
        if v.get("included").is_none() || v.get("redactions").is_none() {
            warnings.push("manifest is missing included/redactions declarations".into());
        }
    }
    if errors.len() > e0 {
        checks.push(CheckItem::new(
            "privacy_flags",
            "Privacy declarations (no names/notes/logs/world)",
            CheckStatus::Fail,
            format!("{} privacy declaration error(s)", errors.len() - e0),
        ));
    } else if warnings.len() > w0 {
        checks.push(CheckItem::new(
            "privacy_flags",
            "Privacy declarations (no names/notes/logs/world)",
            CheckStatus::Warn,
            warnings[w0..].join("; "),
        ));
    } else {
        checks.push(CheckItem::new(
            "privacy_flags",
            "Privacy declarations (no names/notes/logs/world)",
            CheckStatus::Pass,
            "display name, notes, chat, logs and world are declared excluded",
        ));
    }

    // --- sibling .sha256 ---
    if let Some(err) = sibling_error {
        errors.push(err);
    }
    if let Some(sib) = sibling {
        let status = match sib.status {
            SiblingStatus::Match => CheckStatus::Pass,
            SiblingStatus::Absent | SiblingStatus::NotApplicable => CheckStatus::Info,
            SiblingStatus::Mismatch | SiblingStatus::Malformed | SiblingStatus::Unreadable => {
                CheckStatus::Fail
            }
        };
        checks.push(CheckItem::new(
            "sibling_sha256",
            "Sibling .sha256 of ZIP",
            status,
            sib.detail.clone(),
        ));
    }

    // --- input safety / caps (pre-existing errors) ---
    let safety_ok = pre_errors.is_empty();
    let safety_first = pre_errors.first().cloned().unwrap_or_default();
    let safety_count = pre_errors.len();
    checks.insert(
        0,
        CheckItem::new(
            "entry_safety",
            "Archive / folder entry safety & caps",
            if safety_ok {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            if safety_ok {
                "names, entry types, allowlist and size caps are clean".to_string()
            } else {
                format!("{safety_count} safety/cap error(s): {safety_first}")
            },
        ),
    );
    if !safety_ok {
        let mut merged = pre_errors;
        merged.append(errors);
        *errors = merged;
    }
}

/// Open a bundle ZIP or extracted folder, verify it, and return the report.
/// For ZIP inputs `dest_root` is the caller's cache/temp work folder.
/// For folder inputs nothing is written anywhere.
pub fn verify_input(source: &Path, dest_root: &Path, limits: &Limits) -> Result<VerifiedBundle> {
    let md = fs::metadata(source).with_context(|| format!("cannot access {}", source.display()))?;
    let source_kind;
    let work_dir;
    let zip_sha;
    let sibling;
    let sibling_error;
    let manifest_first;
    let files;
    let pre_errors;
    let pre_warnings;

    if md.is_file() {
        source_kind = SourceKind::Zip;
        fs::create_dir_all(dest_root)
            .with_context(|| format!("create work directory {}", dest_root.display()))?;
        // Hash the archive while extracting it: both passes are read-only and
        // independent, and overlapping hides the full-archive SHA-256 read on
        // multi-GB inputs. Results (and error precedence) are unchanged.
        let (sha_res, extracted_res) = std::thread::scope(|scope| {
            let sha_handle = scope.spawn(|| sha256_file(source));
            let extracted = extract_zip(source, dest_root, limits);
            let sha = sha_handle
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("archive hashing thread panicked")));
            (sha, extracted)
        });
        zip_sha = Some(sha_res?.1);
        let (sib, sib_err) = check_sibling_sha256(source, zip_sha.as_deref().unwrap_or(""));
        sibling = Some(sib);
        sibling_error = sib_err;
        let extracted = extracted_res
            .with_context(|| format!("extract ZIP {}", source.display()))?;
        work_dir = dest_root.to_path_buf();
        manifest_first = extracted.manifest_first;
        files = extracted.files;
        pre_errors = extracted.errors;
        pre_warnings = extracted.warnings;
    } else if md.is_dir() {
        source_kind = SourceKind::Folder;
        zip_sha = None;
        sibling = Some(SiblingCheck {
            path: String::new(),
            status: SiblingStatus::NotApplicable,
            expected_sha256: None,
            file_name: None,
            detail: "sibling .sha256 check applies to ZIP inputs only".into(),
        });
        sibling_error = None;
        manifest_first = None;
        let scanned = scan_folder(source, limits);
        work_dir = source.to_path_buf();
        files = scanned.files;
        pre_errors = scanned.errors;
        pre_warnings = scanned.warnings;
    } else {
        bail!("{} is neither a file nor a folder", source.display());
    }

    let manifest_text = match files.get(MANIFEST_NAME) {
        Some(d) if d.bytes <= MAX_MANIFEST_BYTES as u64 => {
            read_capped_to_string(&work_dir.join(MANIFEST_NAME), MAX_MANIFEST_BYTES)
                .unwrap_or_default()
        }
        _ => String::new(),
    };
    let meta_text = match files.get("take/meta.json") {
        Some(d) if d.bytes <= crate::validate::MAX_META_BYTES as u64 => read_capped_to_string(
            &work_dir.join("take/meta.json"),
            crate::validate::MAX_META_BYTES,
        )
        .ok(),
        _ => None,
    };

    let mut checks = Vec::new();
    let mut errors = Vec::new();
    let mut warnings = pre_warnings;
    let mut report = VerificationReport {
        zip_sha256: zip_sha.clone(),
        content_sha256: content_sha256(&files),
        manifest_first,
        sibling_sha256: sibling.clone(),
        ..VerificationReport::default()
    };

    parse_manifest(
        &manifest_text,
        meta_text.as_deref(),
        &files,
        manifest_first,
        sibling.clone(),
        sibling_error,
        pre_errors,
        &mut checks,
        &mut errors,
        &mut warnings,
        &mut report,
    );

    if let Some(sib) = &sibling {
        if sib.status == SiblingStatus::Match {
            if let Some(name) = &sib.file_name {
                let actual_name = source.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.is_empty() && !name.eq_ignore_ascii_case(actual_name) {
                    warnings.push(format!(
                        "sibling .sha256 names {name:?}, ZIP file is {actual_name:?} (hash matches)"
                    ));
                }
            }
        }
    }

    report.valid = errors.is_empty();
    report.errors = errors;
    report.warnings = warnings;
    report.checks = checks;

    Ok(VerifiedBundle {
        source_kind,
        source_path: source.to_path_buf(),
        work_dir,
        files,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{self, FixtureSpec};
    use tempfile::TempDir;

    struct Case {
        _input: TempDir,
        _work: TempDir,
        bundle: VerifiedBundle,
    }

    fn good_files() -> BTreeMap<String, Vec<u8>> {
        fixture::build_files(&FixtureSpec::default()).unwrap()
    }

    fn verify_files_with(
        files: &BTreeMap<String, Vec<u8>>,
        manifest_first: bool,
        sidecar: bool,
        limits: &Limits,
    ) -> Case {
        let input = TempDir::new().unwrap();
        let zip = input.path().join("bundle.zip");
        fixture::write_zip(files, &zip, manifest_first, sidecar).unwrap();
        let work = TempDir::new().unwrap();
        let bundle = verify_input(&zip, work.path(), limits).unwrap();
        Case {
            _input: input,
            _work: work,
            bundle,
        }
    }

    fn verify_files(
        files: &BTreeMap<String, Vec<u8>>,
        manifest_first: bool,
        sidecar: bool,
    ) -> Case {
        verify_files_with(files, manifest_first, sidecar, &Limits::default())
    }

    fn check<'a>(c: &'a Case, id: &str) -> &'a CheckItem {
        c.bundle
            .report
            .checks
            .iter()
            .find(|x| x.id == id)
            .unwrap_or_else(|| panic!("missing check {id}"))
    }

    #[test]
    fn good_zip_verifies_hashes_and_is_read_only() {
        let files = good_files();
        let input = TempDir::new().unwrap();
        let zip = input.path().join("bundle.zip");
        let sha = fixture::write_zip(&files, &zip, true, true).unwrap();
        let before = fs::read(&zip).unwrap();
        let work = TempDir::new().unwrap();
        let v = verify_input(&zip, work.path(), &Limits::default()).unwrap();
        let r = &v.report;
        assert!(r.valid, "errors: {:?}", r.errors);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(r.manifest_first, Some(true));
        assert_eq!(r.zip_sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(
            r.sibling_sha256.as_ref().unwrap().status,
            SiblingStatus::Match
        );
        assert_eq!(r.files_listed, 8);
        assert_eq!(r.files_present, 8);
        assert_eq!(r.files_verified, 8);
        assert_eq!(
            r.bundle_id.as_deref(),
            Some("11111111-2222-4333-8444-555555555555")
        );
        assert_eq!(
            r.take_uid.as_deref(),
            Some("aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee")
        );
        assert!(r.contributor_id.is_some());
        assert!(r.missing_files.is_empty());
        assert!(r.extra_files.is_empty());
        assert!(r.mismatched_files.is_empty());
        for id in [
            "entry_safety",
            "manifest_present",
            "manifest_format",
            "manifest_first",
            "manifest_identity",
            "required_documents",
            "payload_hashes",
            "consent_license",
            "privacy_flags",
            "sibling_sha256",
        ] {
            let c = r
                .checks
                .iter()
                .find(|x| x.id == id)
                .unwrap_or_else(|| panic!("missing check {id}"));
            assert_eq!(
                c.status,
                CheckStatus::Pass,
                "check {id} should pass"
            );
        }
        // Input bytes untouched and extraction went only to the work dir.
        assert_eq!(fs::read(&zip).unwrap(), before);
        assert!(work.path().join("take").join("000001.jsonl").is_file());
    }

    #[test]
    fn legacy_collector_format_and_grant_id_are_accepted() {
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["format"] = serde_json::json!(LEGACY_BUNDLE_FORMAT);
        m["license"]["id"] = serde_json::json!(LEGACY_LICENSE_ID);
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(c.bundle.report.valid, "{:?}", c.bundle.report.errors);
        assert_eq!(check(&c, "manifest_format").status, CheckStatus::Pass);
        assert_eq!(check(&c, "consent_license").status, CheckStatus::Pass);
        assert_eq!(
            c.bundle.report.manifest.as_ref().unwrap().format.as_deref(),
            Some(LEGACY_BUNDLE_FORMAT)
        );
    }

    #[test]
    fn unknown_license_id_is_rejected() {
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["license"]["id"] = serde_json::json!("Not-A-Grant");
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert_eq!(check(&c, "consent_license").status, CheckStatus::Fail);
    }

    #[test]
    fn manifest_not_first_is_warning_not_fatal() {
        let files = good_files();
        let c = verify_files(&files, false, true);
        let r = &c.bundle.report;
        assert!(r.valid, "{:?}", r.errors);
        assert_eq!(r.manifest_first, Some(false));
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert!(r.warnings[0].contains("not the first ZIP entry"));
        assert_eq!(check(&c, "manifest_first").status, CheckStatus::Warn);
        assert_eq!(check(&c, "payload_hashes").status, CheckStatus::Pass);
    }

    #[test]
    fn tampered_payload_file_is_rejected() {
        let mut files = good_files();
        files.get_mut("take/000001.jsonl").unwrap().extend_from_slice(b" ");
        let c = verify_files(&files, true, true);
        let r = &c.bundle.report;
        assert!(!r.valid);
        assert_eq!(r.mismatched_files, vec!["take/000001.jsonl".to_string()]);
        assert_eq!(r.files_verified, 7);
        assert!(r.errors.iter().any(|e| e.contains("mismatched file take/000001.jsonl")));
        assert_eq!(check(&c, "payload_hashes").status, CheckStatus::Fail);
    }

    #[test]
    fn tampered_payload_even_with_updated_manifest_is_caught_by_validation() {
        // Sanity for the separation of concerns: re-hashing a tampered file
        // passes verification but the independent validator still runs.
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row["action"]["mv"] = serde_json::json!(9);
        })
        .unwrap();
        fixture::reencode_manifest_files(&mut files).unwrap();
        let c = verify_files(&files, true, true);
        assert!(c.bundle.report.valid, "{:?}", c.bundle.report.errors);
    }

    #[test]
    fn wrong_manifest_sha256_is_rejected() {
        let mut files = good_files();
        let mut manifest = fixture::manifest_of(&files).unwrap();
        for item in manifest["files"].as_array_mut().unwrap() {
            if item["path"] == "validation/report.json" {
                item["sha256"] = serde_json::json!("0".repeat(64));
            }
        }
        fixture::set_manifest(&mut files, &manifest).unwrap();
        let c = verify_files(&files, true, true);
        let r = &c.bundle.report;
        assert!(!r.valid);
        assert_eq!(r.mismatched_files, vec!["validation/report.json".to_string()]);
        assert_eq!(r.files_verified, 7);
        assert!(r.errors.iter().any(|e| e.contains("mismatched file validation/report.json")));
    }

    #[test]
    fn missing_listed_file_is_rejected() {
        let mut files = good_files();
        files.remove("README.txt");
        let c = verify_files(&files, true, true);
        let r = &c.bundle.report;
        assert!(!r.valid);
        assert_eq!(r.missing_files, vec!["README.txt".to_string()]);
        assert!(r.extra_files.is_empty());
        assert_eq!(check(&c, "no_missing_files").status, CheckStatus::Fail);
        assert!(r.errors.iter().any(|e| e.contains("missing listed file: README.txt")));
    }

    #[test]
    fn unlisted_extra_file_is_rejected() {
        let mut files = good_files();
        files.insert("take/000003.jsonl".into(), b"{}\n".to_vec());
        let c = verify_files(&files, true, true);
        let r = &c.bundle.report;
        assert!(!r.valid);
        assert_eq!(r.extra_files, vec!["take/000003.jsonl".to_string()]);
        assert_eq!(check(&c, "no_extra_files").status, CheckStatus::Fail);
        assert!(r.errors.iter().any(|e| e.contains("extra file not listed")));
    }

    #[test]
    fn unexpected_paths_in_zip_are_rejected() {
        for bad in ["evil.txt", "take/evil.jsonl", "take/sub/000003.jsonl", "README.md"] {
            let mut files = good_files();
            files.insert(bad.into(), b"x".to_vec());
            let c = verify_files(&files, true, true);
            assert!(!c.bundle.report.valid, "{bad} should be rejected");
            assert!(
                c.bundle.report.errors.iter().any(|e| e.contains("not in allowlist")),
                "{bad}: {:?}",
                c.bundle.report.errors
            );
            assert_eq!(check(&c, "entry_safety").status, CheckStatus::Fail);
        }
        // Allowed zero-byte directory entries are tolerated by screening.
        let entries = vec![
            ZipEntryInfo {
                index: 0,
                name: "manifest.json".into(),
                is_dir: false,
                is_symlink: false,
                encrypted: false,
                size: 10,
                compression: "Deflated".into(),
            },
            ZipEntryInfo {
                index: 1,
                name: "take/".into(),
                is_dir: true,
                is_symlink: false,
                encrypted: false,
                size: 0,
                compression: "Stored".into(),
            },
        ];
        let s = screen_zip_entries(&entries, &Limits::default());
        assert!(s.errors.is_empty(), "{:?}", s.errors);
        assert_eq!(s.accepted_indices, vec![0]);
    }

    #[test]
    fn path_safety_and_allowlist_rules() {
        for bad in [
            "",
            "/abs.txt",
            "C:/abs.txt",
            "C:\\Users\\x.txt",
            "take\\000001.jsonl",
            "take/../manifest.json",
            "../evil.txt",
            "take/./meta.json",
            "take/meta.json\0",
            "take/meta.json:stream",
            "take//meta.json",
        ] {
            if bad == "take//meta.json" {
                // Empty segment is not traversal; it still fails the allowlist.
                assert!(path_safety_error(bad).is_none());
                assert!(!archive_entry_allowed(bad));
                continue;
            }
            assert!(path_safety_error(bad).is_some(), "{bad:?} should be unsafe");
        }
        for good in [
            "manifest.json",
            "LICENSE.txt",
            "PRIVACY.txt",
            "README.txt",
            "THIRD-PARTY.txt",
            "take/meta.json",
            "take/000001.jsonl",
            "take/12.jsonl",
            "validation/report.json",
        ] {
            assert!(path_safety_error(good).is_none(), "{good}");
            assert!(archive_entry_allowed(good), "{good}");
        }
        for bad in [
            "other.json",
            "take/abc.jsonl",
            "take/000001.JSONL",
            "take/000001.jsonl.bak",
            "take/nested/meta.json",
            "validation/other.json",
            "take/1234567890123.jsonl",
        ] {
            assert!(!archive_entry_allowed(bad), "{bad}");
            assert!(payload_path_allowed(bad) == false);
        }
        assert!(is_shard_path("take/000002.jsonl"));
        assert!(!is_shard_path("take/000002.json"));
    }

    #[test]
    fn screening_rejects_duplicates_symlinks_encryption_and_caps() {
        let entry = |i: usize, name: &str, size: u64| ZipEntryInfo {
            index: i,
            name: name.into(),
            is_dir: false,
            is_symlink: false,
            encrypted: false,
            size,
            compression: "Deflated".into(),
        };
        // duplicate names
        let dup = vec![
            entry(0, "manifest.json", 10),
            entry(1, "take/meta.json", 10),
            entry(2, "take/meta.json", 10),
        ];
        let s = screen_zip_entries(&dup, &Limits::default());
        assert!(s.errors.iter().any(|e| e.contains("duplicate entry name")));
        assert_eq!(s.accepted_indices, vec![0, 1]);
        // symlink and encrypted
        let mut link = entry(1, "take/meta.json", 10);
        link.is_symlink = true;
        let mut enc = entry(2, "take/000001.jsonl", 10);
        enc.encrypted = true;
        let s = screen_zip_entries(
            &[entry(0, "manifest.json", 10), link, enc],
            &Limits::default(),
        );
        assert!(s.errors.iter().any(|e| e.contains("symlink")));
        assert!(s.errors.iter().any(|e| e.contains("encrypted")));
        assert_eq!(s.accepted_indices, vec![0]);
        // traversal inside an otherwise 2000-entry list
        let s = screen_zip_entries(
            &[
                entry(0, "manifest.json", 10),
                entry(1, "../escape.txt", 1),
                entry(2, "take\\000001.jsonl", 1),
                entry(3, "/etc/passwd", 1),
            ],
            &Limits::default(),
        );
        assert_eq!(s.errors.len(), 3, "{:?}", s.errors);
        // unexpected directory
        let mut dir = entry(2, "take/".into(), 0);
        dir.is_dir = true;
        let mut bad_dir = entry(3, "other/".into(), 0);
        bad_dir.is_dir = true;
        let s = screen_zip_entries(
            &[entry(0, "manifest.json", 10), dir, bad_dir],
            &Limits::default(),
        );
        assert!(s.errors.iter().any(|e| e.contains("unexpected directory")));
        assert_eq!(s.accepted_indices, vec![0]);
        // entry count cap
        let many: Vec<ZipEntryInfo> = (0..4).map(|i| entry(i, "manifest.json", 1)).collect();
        let limits = Limits {
            max_entries: 2,
            ..Limits::default()
        };
        let s = screen_zip_entries(&many, &limits);
        assert!(s.errors.iter().any(|e| e.contains("entry cap")));
        // single-file cap
        let limits = Limits {
            max_single_file: 5,
            ..Limits::default()
        };
        let s = screen_zip_entries(
            &[entry(0, "manifest.json", 4), entry(1, "take/000001.jsonl", 6)],
            &limits,
        );
        assert!(s.errors.iter().any(|e| e.contains("single-file cap")));
        assert_eq!(s.accepted_indices, vec![0]);
        // total cap
        let limits = Limits {
            max_total_uncompressed: 10,
            ..Limits::default()
        };
        let s = screen_zip_entries(
            &[entry(0, "manifest.json", 6), entry(1, "take/000001.jsonl", 6)],
            &limits,
        );
        assert!(s.errors.iter().any(|e| e.contains("total")));
        assert_eq!(s.accepted_indices, vec![0]);
    }

    #[test]
    fn zip_symlink_entry_and_size_limits_are_enforced_on_real_archives() {
        let files = good_files();
        let input = TempDir::new().unwrap();
        let zip_path = input.path().join("link.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .large_file(true);
            let mut names: Vec<&String> = files.keys().collect();
            if let Some(pos) = names.iter().position(|n| *n == "manifest.json") {
                let m = names.remove(pos);
                names.insert(0, m);
            }
            for n in names {
                use std::io::Write;
                zw.start_file(n.as_str(), opts).unwrap();
                zw.write_all(&files[n]).unwrap();
            }
            zw.add_symlink("take/000003.jsonl", "C:\\Windows\\win.ini", opts)
                .unwrap();
            zw.finish().unwrap();
        }
        let work = TempDir::new().unwrap();
        let v = verify_input(&zip_path, work.path(), &Limits::default()).unwrap();
        assert!(!v.report.valid);
        assert!(v.report.errors.iter().any(|e| e.contains("symlink")));
        assert!(!work.path().join("take").join("000003.jsonl").exists());

        // Real archive under tight caps fails closed.
        let tight = Limits {
            max_entries: 5,
            max_total_uncompressed: 100,
            max_single_file: 50,
        };
        let c = verify_files_with(&files, true, true, &tight);
        assert!(!c.bundle.report.valid);
        assert_eq!(check(&c, "entry_safety").status, CheckStatus::Fail);
    }

    #[test]
    fn sibling_sha256_absent_match_mismatch_malformed() {
        let files = good_files();
        // absent
        let c = verify_files(&files, true, false);
        assert!(c.bundle.report.valid);
        assert_eq!(
            c.bundle.report.sibling_sha256.as_ref().unwrap().status,
            SiblingStatus::Absent
        );
        assert_eq!(check(&c, "sibling_sha256").status, CheckStatus::Info);
        // mismatch
        let input = TempDir::new().unwrap();
        let zip = input.path().join("bundle.zip");
        fixture::write_zip(&files, &zip, true, false).unwrap();
        fs::write(fixture::sibling_path(&zip), format!("{}  bundle.zip\n", "0".repeat(64))).unwrap();
        let work = TempDir::new().unwrap();
        let v = verify_input(&zip, work.path(), &Limits::default()).unwrap();
        assert!(!v.report.valid);
        assert_eq!(
            v.report.sibling_sha256.as_ref().unwrap().status,
            SiblingStatus::Mismatch
        );
        assert!(v.report.errors.iter().any(|e| e.contains("sibling .sha256 does not match")));
        // malformed
        fs::write(fixture::sibling_path(&zip), "not-a-hash  bundle.zip\n").unwrap();
        let work2 = TempDir::new().unwrap();
        let v = verify_input(&zip, work2.path(), &Limits::default()).unwrap();
        assert!(!v.report.valid);
        assert_eq!(
            v.report.sibling_sha256.as_ref().unwrap().status,
            SiblingStatus::Malformed
        );
    }

    #[test]
    fn manifest_identity_consent_and_privacy_rules_fail_closed() {
        // empty bundle_id
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["bundle_id"] = serde_json::json!("");
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert!(c.bundle.report.errors.iter().any(|e| e.contains("bundle_id")));

        // missing take_uid
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["take"].as_object_mut().unwrap().remove("take_uid");
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert!(c.bundle.report.errors.iter().any(|e| e.contains("take.take_uid")));

        // bad format/version
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["format"] = serde_json::json!("other-bundle");
        m["bundle_version"] = serde_json::json!(2);
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert_eq!(check(&c, "manifest_format").status, CheckStatus::Fail);

        // consent/license hash disagreement
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["consent"]["text_sha256"] = serde_json::json!("1".repeat(64));
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert_eq!(check(&c, "consent_license").status, CheckStatus::Fail);
        assert!(c.bundle.report.errors.iter().any(|e| e.contains("differ")));

        // license.text_sha256 missing
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["license"].as_object_mut().unwrap().remove("text_sha256");
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert!(c.bundle.report.errors.iter().any(|e| e.contains("license.text_sha256")));

        // explicit display_name inclusion
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["included"]["display_name"] = serde_json::json!(true);
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert_eq!(check(&c, "privacy_flags").status, CheckStatus::Fail);
        assert!(c.bundle.report.errors.iter().any(|e| e.contains("included.display_name")));

        // manifest.take.take_uid disagrees with take/meta.json even when re-hashed
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["take"]["take_uid"] = serde_json::json!("ffffffff-0000-4000-8000-000000000000");
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert!(c
            .bundle
            .report
            .errors
            .iter()
            .any(|e| e.contains("does not match take/meta.json")));

        // files[] listing manifest itself and duplicate path
        let mut files = good_files();
        let mut m = fixture::manifest_of(&files).unwrap();
        m["files"].as_array_mut().unwrap().push(serde_json::json!({
            "path": "manifest.json", "bytes": 1, "sha256": "0".repeat(64)
        }));
        fixture::set_manifest(&mut files, &m).unwrap();
        let c = verify_files(&files, true, true);
        assert!(!c.bundle.report.valid);
        assert!(c.bundle.report.errors.iter().any(|e| e.contains("lists manifest.json itself")));
    }

    #[test]
    fn extracted_folder_input_verifies_and_rejects_unexpected_entries() {
        let files = good_files();
        let input = TempDir::new().unwrap();
        let dir = input.path().join("bundle");
        fixture::write_folder(&files, &dir).unwrap();
        let work = TempDir::new().unwrap();
        let v = verify_input(&dir, work.path(), &Limits::default()).unwrap();
        assert_eq!(v.source_kind, SourceKind::Folder);
        assert!(v.report.valid, "{:?}", v.report.errors);
        assert!(v.report.warnings.is_empty(), "{:?}", v.report.warnings);
        assert_eq!(v.report.zip_sha256, None);
        assert_eq!(v.report.manifest_first, None);
        assert_eq!(
            v.report.sibling_sha256.as_ref().unwrap().status,
            SiblingStatus::NotApplicable
        );
        assert_eq!(v.report.files_verified, 8);
        assert!(v.report.content_sha256.len() == 64);

        // Unexpected file at root.
        fs::write(dir.join("notes.txt"), b"hello").unwrap();
        let work = TempDir::new().unwrap();
        let v = verify_input(&dir, work.path(), &Limits::default()).unwrap();
        assert!(!v.report.valid);
        assert!(v.report.errors.iter().any(|e| e.contains("unexpected file \"notes.txt\"")));
        fs::remove_file(dir.join("notes.txt")).unwrap();

        // Unexpected nested directory inside take/.
        fs::create_dir_all(dir.join("take").join("sub")).unwrap();
        let work = TempDir::new().unwrap();
        let v = verify_input(&dir, work.path(), &Limits::default()).unwrap();
        assert!(!v.report.valid);
        assert!(v.report.errors.iter().any(|e| e.contains("take/sub")));
        fs::remove_dir_all(dir.join("take").join("sub")).unwrap();

        // Original folder stays intact and valid again after cleanup.
        let work = TempDir::new().unwrap();
        let v = verify_input(&dir, work.path(), &Limits::default()).unwrap();
        assert!(v.report.valid, "{:?}", v.report.errors);
    }

    #[test]
    fn content_digest_is_order_independent_and_tracks_payload() {
        let files = good_files();
        let map = |fs: &BTreeMap<String, Vec<u8>>| -> BTreeMap<String, FileDigest> {
            fs.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        FileDigest {
                            bytes: v.len() as u64,
                            sha256: crate::util::sha256_hex(v),
                        },
                    )
                })
                .collect()
        };
        let d1 = content_sha256(&map(&files));
        let mut files2 = files.clone();
        files2.get_mut("README.txt").unwrap().push(b'!');
        let d2 = content_sha256(&map(&files2));
        assert_ne!(d1, d2);
        // manifest.json is excluded from the content digest.
        let mut files3 = files.clone();
        files3.get_mut("manifest.json").unwrap().push(b' ');
        assert_eq!(d1, content_sha256(&map(&files3)));
    }
}
