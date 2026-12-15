use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::bundle::{
    bundle_file_name, data_grant_sha256, human_duration, CONSENT_VERSION, DATA_GRANT, PRIVACY,
    THIRD_PARTY,
};
use crate::model::{
    iso_utc, new_uuid, now_secs, AppConfig, Profile, SessionRecord, ValidationSummary,
    VersionManifest,
};
use crate::paths::{sha256_file, BundlePaths, DataPaths};
use crate::world::World;

#[derive(Clone, Debug)]
pub struct ExportResult {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
    pub bundle_id: String,
    pub validation: ValidationSummary,
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub destination_dir: PathBuf,
    pub consent_accepted_at: u64,
}

pub fn export_bundle(
    bundle: &BundlePaths,
    data: &DataPaths,
    _world: &World,
    profile: &Profile,
    session: &SessionRecord,
    take_dir: &Path,
    _report: &ValidationSummary,
    opts: &ExportOptions,
    mut progress: impl FnMut(&str, u64, u64),
) -> Result<ExportResult> {
    let bundle_id = new_uuid();
    let created_at = now_secs();
    let version: VersionManifest = crate::model::read_json(&bundle.version_file)
        .context("read VERSION.json for export")?;

    // Fail closed: never build a bundle from a stale or unverified summary.
    // The take is re-checked with the bundled validator immediately before
    // export, and the fresh summary is what goes into the manifest and report.
    progress("Checking the recording", 0, 1);
    let fresh_report = crate::validate::run_check(bundle, take_dir)
        .context("re-check the recording before export")?;
    if !fresh_report.usable() {
        anyhow::bail!(
            "The recording did not pass the structural check when re-checked. Nothing was exported."
        );
    }
    let fresh_summary = fresh_report.summary();
    let report = &fresh_summary;

    let temp_root = data.tmp.join(format!("bundle-{bundle_id}"));
    if temp_root.exists() {
        fs::remove_dir_all(&temp_root)?;
    }
    fs::create_dir_all(temp_root.join("take"))?;
    fs::create_dir_all(temp_root.join("validation"))?;
    let mut files: Vec<Value> = Vec::new();
    let mut payload_bytes = 0u64;

    // Sanitized metadata: no player, note, wall-clock times or world id.
    let meta = crate::session::read_meta_value(take_dir);
    let clean_meta = json!({
        "v": 2,
        "schema": 2,
        "take": session.take_uid,
        "take_uid": session.take_uid,
        "quality": if report.quality.is_empty() {
            if session.quality.is_empty() { "good" } else { session.quality.as_str() }
        } else {
            report.quality.as_str()
        },
        "quality_source": meta.get("quality_source").cloned().unwrap_or(Value::Null),
        "ticks": report.ticks,
        "dropped": report.dropped,
        "shards": meta.get("shards").cloned().unwrap_or(json!(0)),
        "write_errors": report.write_errors,
        "state_errors": report.state_errors,
        "tick_hz": 20,
        "eye_hz": 5,
        "vox16_hz": 5,
        "convention": "state_before_control",
        "bridge_obs": "schema 2 player mode",
        "finalized": true,
        "recovered": session.recovered,
    });
    write_payload(
        &temp_root.join("take").join("meta.json"),
        &serde_json::to_vec_pretty(&clean_meta)?,
        "take/meta.json",
        &mut files,
        &mut payload_bytes,
    )?;

    let mut shards: Vec<PathBuf> = fs::read_dir(take_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .collect();
    shards.sort();
    let total_bytes: u64 = shards
        .iter()
        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
        .sum();
    let mut done = 0u64;
    let mut sanitized_take_bytes = 0u64;
    for shard in &shards {
        let name = shard.file_name().unwrap_or_default().to_string_lossy().to_string();
        let out_path = temp_root.join("take").join(&name);
        let rel = format!("take/{name}");
        let (bytes, hash) = sanitize_shard(shard, &out_path)?;
        files.push(json!({"path": rel, "bytes": bytes, "sha256": hash}));
        sanitized_take_bytes += bytes;
        payload_bytes += bytes;
        done += bytes;
        progress("Writing gameplay rows", done, total_bytes);
    }

    let validation = json!({
        "passed": report.passed,
        "quality": report.quality,
        "rows": report.rows,
        "ticks": report.ticks,
        "duration_s": report.duration_s,
        "view_pct": report.view_pct,
        "cube_pct": report.cube_pct,
        "view_state_pct": report.view_state_pct,
        "dropped": report.dropped,
        "state_errors": report.state_errors,
        "write_errors": report.write_errors,
        "errors": report.errors,
        "warnings": report.warnings,
        // Sanitizing rows changes their byte length, so the bundle report
        // records the exported shard bytes, not the local take's size.
        "bytes": sanitized_take_bytes,
    });
    let validation_bytes = serde_json::to_vec_pretty(&validation)?;
    write_payload(
        &temp_root.join("validation").join("report.json"),
        &validation_bytes,
        "validation/report.json",
        &mut files,
        &mut payload_bytes,
    )?;

    let readme = format!(
        "Ferncove Recorder bundle\n\
         Bundle ID: {bundle_id}\n\
         Created: {created}\n\
         Duration: {duration}\n\n\
         Layout:\n\
         take/meta.json and take/NNNNNN.jsonl are loadable by\n\
         `ferncove dataset check --dir take` and the game trainer.\n\
         validation/report.json is a sanitized quality summary.\n\
         LICENSE.txt is the Ferncove Data Grant.\n\
         THIRD-PARTY.txt lists the bundled software licenses.\n\n\
         This bundle contains no world save, logs, chat, free-text notes,\n\
         player alias or display name. The gameplay rows have the player name\n\
         and wall-clock timestamp removed.\n",
        created = iso_utc(created_at, true),
        duration = human_duration(report.duration_s)
    );
    write_payload(
        &temp_root.join("README.txt"),
        readme.as_bytes(),
        "README.txt",
        &mut files,
        &mut payload_bytes,
    )?;
    write_payload(
        &temp_root.join("LICENSE.txt"),
        DATA_GRANT.as_bytes(),
        "LICENSE.txt",
        &mut files,
        &mut payload_bytes,
    )?;
    write_payload(
        &temp_root.join("PRIVACY.txt"),
        PRIVACY.as_bytes(),
        "PRIVACY.txt",
        &mut files,
        &mut payload_bytes,
    )?;
    write_payload(
        &temp_root.join("THIRD-PARTY.txt"),
        THIRD_PARTY.as_bytes(),
        "THIRD-PARTY.txt",
        &mut files,
        &mut payload_bytes,
    )?;

    let manifest = json!({
        "format": "ferncove-bundle",
        "bundle_version": 1,
        "bundle_id": bundle_id,
        "created_at_utc": iso_utc(created_at, true),
        "time_precision": "hour",
        "collector": {
            "version": crate::APP_VERSION,
            "platform": "windows-x64",
            "protocol": crate::COLLECTOR_PROTOCOL,
        },
        "game": {
            "engine": "luanti",
            "engine_version": version.luanti,
            "game": "mineclonia",
            "game_version": version.mineclonia,
            "release": version.release,
        },
        "mods": version.mods,
        "validator": {
            "sha256": version.validator_sha256,
        },
        "schemas": {
            "take": crate::RECORDER_SCHEMA,
            "row": 2,
            "bridge": 2,
        },
        "contributor": {
            "id": profile.contributor_id,
            "display_name_included": false,
        },
        "consent": {
            "version": CONSENT_VERSION,
            "text_sha256": data_grant_sha256(),
            "accepted_at_utc": iso_utc(opts.consent_accepted_at, true),
            "scope": ["research", "training", "evaluation", "derived_models"],
        },
        "license": {
            "id": "Ferncove-Data-Grant-1",
            "text_sha256": data_grant_sha256(),
        },
        "take": {
            "take_uid": session.take_uid,
            "quality": report.quality,
            "recovered": session.recovered,
            "duration_s": report.duration_s,
            "rows": report.rows,
            "ticks": report.ticks,
            "world_id_included": false,
        },
        "included": {
            "take": true,
            "take_meta": true,
            "quality_report": true,
            "world": false,
            "logs": false,
            "chat": false,
            "notes": false,
            "display_name": false,
        },
        "redactions": {
            "removed_row_fields": ["name", "t", "note", "quality", "task", "goal_dir", "goal_dist"],
            "removed_meta_fields": ["player", "note", "notes", "session_id", "world_id", "started", "ended"],
            "player_entities_removed": true,
            "archive_paths_relative": true,
        },
        "validation": {
            "passed": report.passed,
            "errors": report.errors,
            "warnings": report.warnings,
            "duration_s": report.duration_s,
            "view_pct": report.view_pct,
            "cube_pct": report.cube_pct,
            "view_state_pct": report.view_state_pct,
            "dropped": report.dropped,
            "state_errors": report.state_errors,
            "write_errors": report.write_errors,
            "bytes": sanitized_take_bytes,
        },
        "files": files,
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    fs::write(temp_root.join("manifest.json"), &manifest_bytes)?;

    let dest_dir = &opts.destination_dir;
    fs::create_dir_all(dest_dir)?;
    let mut name = bundle_file_name(&bundle_id, created_at);
    let mut zip_path = dest_dir.join(&name);
    let mut n = 2;
    while zip_path.exists() {
        name = bundle_file_name(&bundle_id, created_at).replace(".zip", &format!("-{n}.zip"));
        zip_path = dest_dir.join(&name);
        n += 1;
    }
    let part = zip_path.with_extension("zip.part");
    let file = fs::File::create(&part)?;
    let mut zip = ZipWriter::new(file);
    let opts_zip = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    // The manifest goes first so a recipient can inspect it before reading the
    // large data shards.
    zip.start_file("manifest.json", opts_zip)?;
    zip.write_all(&manifest_bytes)?;
    let mut paths = Vec::new();
    collect_files(&temp_root, &temp_root, &mut paths)?;
    paths.sort();
    for p in paths {
        let rel = p.strip_prefix(&temp_root)?.to_string_lossy().replace('\\', "/");
        zip.start_file(rel, opts_zip)?;
        let mut f = fs::File::open(&p)?;
        std::io::copy(&mut f, &mut zip)?;
    }
    let file = zip.finish()?;
    file.sync_all()?;
    drop(file);
    let zip_hash = sha256_file(&part)?;
    fs::rename(&part, &zip_path)
        .with_context(|| format!("rename {} -> {}", part.display(), zip_path.display()))?;
    fs::write(
        zip_path.with_extension("zip.sha256"),
        format!("{zip_hash}  {name}\n"),
    )?;
    let _ = fs::remove_dir_all(&temp_root);
    let bytes = fs::metadata(&zip_path)?.len();
    progress("Bundle ready", 1, 1);
    Ok(ExportResult {
        path: zip_path,
        sha256: zip_hash,
        bytes,
        bundle_id,
        validation: fresh_summary,
    })
}

fn write_payload(
    path: &Path,
    bytes: &[u8],
    rel: &str,
    files: &mut Vec<Value>,
    total: &mut u64,
) -> Result<()> {
    fs::write(path, bytes)?;
    let hash = {
        let mut h = Sha256::new();
        h.update(bytes);
        format!("{:x}", h.finalize())
    };
    files.push(json!({"path": rel, "bytes": bytes.len(), "sha256": hash}));
    *total += bytes.len() as u64;
    Ok(())
}

fn sanitize_shard(src: &Path, dst: &Path) -> Result<(u64, String)> {
    let input = fs::File::open(src)?;
    let mut reader = BufReader::new(input);
    let mut out = fs::File::create(dst)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let mut value: Value = serde_json::from_str(line.trim())?;
        sanitize_row(&mut value);
        let mut encoded = serde_json::to_vec(&value)?;
        encoded.push(b'\n');
        out.write_all(&encoded)?;
        hasher.update(&encoded);
        bytes += encoded.len() as u64;
    }
    out.flush()?;
    Ok((bytes, format!("{:x}", hasher.finalize())))
}

fn sanitize_row(row: &mut Value) {
    let Some(obj) = row.as_object_mut() else {
        return;
    };
    for k in [
        "name",
        "t",
        "note",
        "quality",
        "task",
        "goal_dir",
        "goal_dist",
    ] {
        obj.remove(k);
    }
    if let Some(target) = obj.get_mut("br_target") {
        sanitize_entity(target);
    }
    if let Some(view) = obj.get_mut("view") {
        if let Some(entities) = view
            .get_mut("entities")
            .and_then(|e| e.as_array_mut())
        {
            for e in entities {
                sanitize_entity(e);
            }
        }
    }
}

fn sanitize_entity(entity: &mut Value) {
    let Some(obj) = entity.as_object_mut() else {
        return;
    };
    obj.remove("guid");
    if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
        if name.starts_with("player:") {
            obj.insert("name".into(), json!("player"));
        }
    }
    if let Some(name) = obj.get("itemstring").and_then(|v| v.as_str()) {
        if name.contains("player:") {
            obj.remove("itemstring");
        }
    }
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if entry.file_type()?.is_dir() {
            collect_files(root, &p, out)?;
        } else if p != root.join("manifest.json") {
            out.push(p);
        }
    }
    Ok(())
}

pub fn default_export_dir(config: &AppConfig) -> PathBuf {
    config
        .last_export_dir
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|p| p.join("Documents").join("Ferncove Contributions"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join("Ferncove Contributions"))
}

pub fn estimate_take_bytes(take_dir: &Path) -> u64 {
    fs::read_dir(take_dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

pub fn read_take_meta(take_dir: &Path) -> Value {
    crate::session::read_meta_value(take_dir)
}

pub fn summary_from_session(session: &SessionRecord) -> Option<ValidationSummary> {
    session.validation.clone()
}

pub fn write_export_record(
    session: &mut SessionRecord,
    result: &ExportResult,
    data: &DataPaths,
) -> Result<()> {
    session.exports.push(crate::model::ExportRecord {
        path: result.path.to_string_lossy().to_string(),
        sha256: result.sha256.clone(),
        created_at: now_secs(),
    });
    session.save(&data.root)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_row_drops_identifying_fields_and_entity_refs() {
        let mut row = json!({
            "tick": 1,
            "name": "Alice",
            "t": 123,
            "note": "secret",
            "quality": "good",
            "task": "authored",
            "br_target": {"name": "player:Bob", "guid": 7, "itemstring": "player:Bob"},
            "view": {"entities": [{"name": "player:Carol", "guid": 8, "itemstring": "player:Carol"}]}
        });
        sanitize_row(&mut row);
        let encoded = serde_json::to_string(&row).unwrap();
        for banned in ["Alice", "Bob", "Carol", "secret", "authored", "guid", "player:"] {
            assert!(!encoded.contains(banned), "row leaked {banned}: {encoded}");
        }
        assert_eq!(row["tick"], json!(1));
        assert_eq!(row["br_target"]["name"], json!("player"));
        assert_eq!(row["view"]["entities"][0]["name"], json!("player"));
    }

    #[test]
    fn sanitize_shard_rewrites_clean_jsonl_with_matching_hash() {
        let dir = std::env::temp_dir().join(format!("ferncove-export-test-{}", new_uuid()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("000001.jsonl");
        let dst = dir.join("clean.jsonl");
        fs::write(
            &src,
            concat!(
                "{\"tick\":1,\"name\":\"Alice\",\"t\":10,\"act\":{\"fwd\":1}}\n",
                "\n",
                "{\"tick\":2,\"view\":{\"entities\":[{\"name\":\"player:Bob\",\"guid\":9}]}}\n"
            ),
        )
        .unwrap();
        let (bytes, hash) = sanitize_shard(&src, &dst).unwrap();
        let out = fs::read_to_string(&dst).unwrap();
        assert!(!out.contains("Alice"));
        assert!(!out.contains("Bob"));
        assert!(!out.contains("guid"));
        assert_eq!(out.lines().count(), 2);
        assert_eq!(bytes, out.len() as u64);
        let expected = format!("{:x}", Sha256::digest(out.as_bytes()));
        assert_eq!(hash, expected);
        fs::remove_dir_all(&dir).unwrap();
    }
}

pub fn bundle_readme_placeholder() -> &'static str {
    "See README.txt in the bundle."
}
