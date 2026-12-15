//! Synthetic collector-bundle fixtures for tests (and demos). Everything is
//! generated in memory; no external data files are used.
//!
//! The fixture models the sanitized output of `experiments/collector`:
//! schema-2 rows with view RLE (`rle2_v1`, 48x27) every 4 ticks and vox16
//! every 8 ticks, a sanitized `take/meta.json`, `validation/report.json`,
//! four notices, and a `manifest.json` that hashes every payload file.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::bundle::BUNDLE_FORMAT;
use crate::util::{sha256_file, sha256_hex};
use crate::view::{rle_encode, MISS_DIST_Q, VIEW_CELLS, VIEW_H, VIEW_W};

#[derive(Clone, Debug)]
pub struct FixtureSpec {
    pub bundle_id: String,
    pub take_uid: String,
    pub contributor_id: String,
    pub created_at_utc: String,
    pub accepted_at_utc: String,
    pub quality: String,
    /// Total rows (ticks 1..=rows). Must be >= 8 and even.
    pub rows: usize,
    /// Extra text placed in README.txt so two fixtures can differ in content.
    pub tag: String,
}

impl Default for FixtureSpec {
    fn default() -> Self {
        Self {
            bundle_id: "11111111-2222-4333-8444-555555555555".into(),
            take_uid: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".into(),
            contributor_id: "99999999-8888-4777-8666-555555555555".into(),
            created_at_utc: "2026-12-14T15:00Z".into(),
            accepted_at_utc: "2026-12-14T15:00Z".into(),
            quality: "good".into(),
            rows: 24,
            tag: "default".into(),
        }
    }
}

fn build_grid(tick: u64, with_entity: bool) -> (Vec<u16>, Vec<u16>) {
    let t = tick as usize;
    let mut codes = vec![0u16; VIEW_CELLS];
    let mut dists = vec![MISS_DIST_Q; VIEW_CELLS];
    for y in 13..VIEW_H {
        for x in 0..VIEW_W {
            let i = y * VIEW_W + x;
            codes[i] = ((x + y * 2 + t) % 25) as u16 + 1;
            dists[i] = if y < 20 {
                (8 + ((x + y * 3 + t) % 48)) as u16
            } else {
                (96 + ((x * 5 + y + t) % 150)) as u16
            };
        }
    }
    if with_entity {
        for (x, y, q) in [(23usize, 13usize, 12u16), (10, 13, 24), (11, 13, 28), (36, 14, 40)] {
            let i = y * VIEW_W + x;
            codes[i] = 26; // entity index 0
            dists[i] = q;
        }
    }
    (codes, dists)
}

fn view_json(tick: u64, entity_name: &str) -> Value {
    let (codes, dists) = build_grid(tick, true);
    json!({
        "tick": tick,
        "encoding": "rle2_v1",
        "cells": VIEW_CELLS,
        "dim": [VIEW_W, VIEW_H],
        "fov": [120.0, 90.0],
        "range": 64.0,
        "center": [24, 14],
        "id_runs": rle_encode(&codes),
        "dist_runs": rle_encode(&dists),
        "entities": [{"name": entity_name, "itemstring": null}],
        "ms": 0.4
    })
}

fn vox16_json(tick: u64) -> Value {
    json!({
        "tick": tick,
        "dim": 16,
        "min": [0, 0, 0],
        "runs": [2048, 0, 1024, 3, 1024, 17],
        "missing": 0,
        "ok": true,
        "content_map_ver": 1,
        "light_available": false,
        "reason": ""
    })
}

/// Build the deterministic gameplay rows for a fixture.
pub fn build_rows(spec: &FixtureSpec) -> Vec<Value> {
    let n = spec.rows;
    let mut rows = Vec::with_capacity(n);
    let mut frame_idx = 0u64;
    for tick in 1..=n as u64 {
        let phase = tick % 8;
        // (up, down, left, right, jump, sneak, aux1, dig, place, yaw_steps, pitch_steps)
        let (up, down, left, right, jump, sneak, aux1, dig, place, yaw_steps, pitch_steps) =
            match phase {
                0 => (true, false, false, false, false, false, false, false, false, 0i32, 0i32),
                1 => (true, false, false, false, true, false, false, false, false, 1, 0),
                2 => (false, false, false, true, false, true, false, false, false, -2, 0),
                3 => (false, true, false, false, false, false, true, false, false, 0, 1),
                4 => (false, false, true, false, false, false, false, true, false, 4, -2),
                5 => (true, false, true, false, false, false, false, false, true, 2, 0),
                6 => (false, false, false, false, true, false, false, true, false, -1, 0),
                _ => (false, true, false, true, true, true, true, true, true, -4, 2),
            };
        let dyaw = yaw_steps as f64 * 0.02;
        let dpitch = pitch_steps as f64 * 0.02;
        let mv: u8 = if up && !down {
            1
        } else if down && !up {
            2
        } else if left && !right {
            3
        } else if right && !left {
            4
        } else {
            0
        };
        let yaw_a = (yaw_steps.clamp(-4, 4) + 4) as u8;
        let pitch_a = (pitch_steps.clamp(-2, 2) + 2) as u8;
        let mut buttons = 0u8;
        if jump {
            buttons |= 1;
        }
        if sneak {
            buttons |= 2;
        }
        if aux1 {
            buttons |= 4;
        }
        if dig {
            buttons |= 8;
        }
        if place {
            buttons |= 16;
        }
        let hotbar_action: u8 = if tick == 13 { 4 } else { 0 };
        let hotbar9: u64 = if tick >= 14 { 4 } else { 1 };

        let mut row = serde_json::Map::new();
        row.insert("v".into(), json!(2));
        row.insert("tick".into(), json!(tick));
        row.insert("server_tick".into(), json!(tick));
        row.insert("t_us".into(), json!(tick * 50_000));
        row.insert(
            "pos".into(),
            json!({
                "x": 1.5 + tick as f64 * 0.1,
                "y": 64.0,
                "z": 2.5 - tick as f64 * 0.05
            }),
        );
        row.insert("vel".into(), json!({"x": 0.0, "y": 0.0, "z": 0.0}));
        row.insert("look_dir".into(), json!({"x": 0.0, "y": 0.0, "z": -1.0}));
        row.insert("yaw".into(), json!(tick as f64 * 0.01));
        row.insert("pitch".into(), json!(0.0));
        row.insert("dyaw".into(), json!(dyaw));
        row.insert("dpitch".into(), json!(dpitch));
        row.insert(
            "controls".into(),
            json!({
                "up": up, "down": down, "left": left, "right": right,
                "jump": jump, "sneak": sneak, "aux1": aux1, "sprint": aux1,
                "zoom": false, "dig": dig, "place": place
            }),
        );
        row.insert(
            "action".into(),
            json!({
                "mv": mv, "yaw": yaw_a, "pitch": pitch_a,
                "buttons": buttons, "hotbar": hotbar_action
            }),
        );
        row.insert("hotbar9".into(), json!(hotbar9));
        row.insert(
            "inventory_v2".into(),
            json!({
                "main": [
                    {"slot": 1, "item": "mcl_core:stone", "count": 3, "wear": 0},
                    {"slot": 2, "item": "mcl_farming:apple", "count": 2, "wear": 0}
                ],
                "craft": [], "armor": [], "offhand": [], "hand": [],
                "main_size": 36, "main_width": 9, "craft_size": 9, "craft_width": 3
            }),
        );
        row.insert("hp".into(), json!(20.0));
        row.insert("breath".into(), json!(10.0));
        row.insert("hunger".into(), json!(18.0));
        row.insert("br_tick".into(), json!(tick));
        row.insert("br_connected".into(), json!(true));
        row.insert(
            "br_flags".into(),
            json!({
                "on_ground": true, "in_water": false, "in_lava": false,
                "dead": false, "sprint": aux1, "sneak": sneak
            }),
        );
        row.insert("br_dimension".into(), json!("overworld"));
        row.insert("br_gamemode".into(), json!("survival"));
        if dig || place {
            row.insert(
                "br_target".into(),
                json!({
                    "hit": true, "in_reach": true, "kind": "block",
                    "name": "mcl_core:stone", "distance": 2.5
                }),
            );
        }
        row.insert("server_time".into(), json!(600.0 + tick as f64 * 0.05));
        row.insert("tod".into(), json!(0.5));
        row.insert("day_count".into(), json!(1));
        row.insert("xp".into(), json!(tick as i64));
        row.insert(
            "wielded".into(),
            json!({"name": "mcl_core:stone", "count": 3, "wear": 0}),
        );
        row.insert("wield_index".into(), json!(1));

        if tick % 4 == 2 {
            let entity_name = if frame_idx % 2 == 0 { "mobs:cow" } else { "player" };
            frame_idx += 1;
            row.insert("view_tick".into(), json!(tick));
            row.insert("view".into(), view_json(tick, entity_name));
        }
        if tick % 8 == 4 {
            row.insert("vox16_tick".into(), json!(tick));
            row.insert("vox16".into(), vox16_json(tick));
        }
        rows.push(Value::Object(row));
    }
    rows
}

/// Build all bundle files (including `manifest.json`) in memory.
pub fn build_files(spec: &FixtureSpec) -> Result<BTreeMap<String, Vec<u8>>> {
    if spec.rows < 8 || spec.rows % 2 != 0 || spec.rows > 10_000 {
        bail!("fixture rows must be an even number in 8..=10000");
    }
    let rows = build_rows(spec);
    let split = rows.len() / 2;
    let encode = |slice: &[Value]| -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for r in slice {
            out.extend_from_slice(&serde_json::to_vec(r)?);
            out.push(b'\n');
        }
        Ok(out)
    };
    let shard1 = encode(&rows[..split])?;
    let shard2 = encode(&rows[split..])?;
    let total_rows = rows.len() as u64;
    let ticks = total_rows;
    let duration_s = ticks as f64 / 20.0;
    let views = rows
        .iter()
        .filter(|r| r.get("view").map(|v| !v.is_null()).unwrap_or(false))
        .count() as u64;
    let cubes = rows
        .iter()
        .filter(|r| r.get("vox16").map(|v| !v.is_null()).unwrap_or(false))
        .count() as u64;
    let view_pct = 100.0 * views as f64 / total_rows as f64;
    let cube_pct = 100.0 * cubes as f64 / total_rows as f64;
    let bytes = (shard1.len() + shard2.len()) as u64;

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let license = "Ferncove Data Grant (synthetic fixture text for tests)\n\n\
        1. Contributed gameplay may be used for research, training, evaluation and derived models.\n";
    let license_sha = sha256_hex(license.as_bytes());

    let meta = json!({
        "v": 2,
        "schema": 2,
        "take": spec.take_uid,
        "take_uid": spec.take_uid,
        "quality": spec.quality,
        "quality_source": "auto",
        "ticks": ticks,
        "dropped": 0,
        "shards": 2,
        "write_errors": 0,
        "state_errors": 0,
        "tick_hz": 20,
        "eye_hz": 5,
        "vox16_hz": 5,
        "convention": "state_before_control",
        "bridge_obs": "schema 2 player mode",
        "finalized": true,
        "recovered": false
    });
    let report = json!({
        "passed": true,
        "quality": spec.quality,
        "rows": total_rows,
        "ticks": ticks,
        "duration_s": duration_s,
        "view_pct": view_pct,
        "cube_pct": cube_pct,
        "view_state_pct": 100.0,
        "dropped": 0,
        "state_errors": 0,
        "write_errors": 0,
        "errors": 0,
        "warnings": 0,
        "bytes": bytes
    });
    files.insert("take/meta.json".into(), serde_json::to_vec_pretty(&meta)?);
    files.insert("take/000001.jsonl".into(), shard1);
    files.insert("take/000002.jsonl".into(), shard2);
    files.insert("validation/report.json".into(), serde_json::to_vec_pretty(&report)?);
    files.insert("LICENSE.txt".into(), license.as_bytes().to_vec());
    files.insert(
        "README.txt".into(),
        format!(
            "Ferncove Recorder bundle (synthetic fixture)\nBundle ID: {}\nTag: {}\n\
             This bundle contains no display name, notes or wall-clock timestamps.\n",
            spec.bundle_id, spec.tag
        )
        .into_bytes(),
    );
    files.insert(
        "PRIVACY.txt".into(),
        b"Privacy notice (synthetic fixture): no screen, chat, logs or account data.\n".to_vec(),
    );
    files.insert(
        "THIRD-PARTY.txt".into(),
        b"Third-party notices (synthetic fixture).\n".to_vec(),
    );

    let mut listed = Vec::new();
    for (path, bytes) in &files {
        listed.push(json!({
            "path": path,
            "bytes": bytes.len() as u64,
            "sha256": sha256_hex(bytes)
        }));
    }
    let manifest = json!({
        "format": BUNDLE_FORMAT,
        "bundle_version": 1,
        "bundle_id": spec.bundle_id,
        "created_at_utc": spec.created_at_utc,
        "time_precision": "hour",
        "collector": {"version": "0.1.0", "platform": "windows-x64", "protocol": 1},
        "game": {
            "engine": "luanti", "engine_version": "5.18.1",
            "game": "mineclonia", "game_version": "0.124.1", "release": "0.1.0"
        },
        "mods": {},
        "validator": {"sha256": "0".repeat(64)},
        "schemas": {"take": 2, "row": 2, "bridge": 2},
        "contributor": {"id": spec.contributor_id, "display_name_included": false},
        "consent": {
            "version": "1.0",
            "text_sha256": license_sha,
            "accepted_at_utc": spec.accepted_at_utc,
            "scope": ["research", "training", "evaluation", "derived_models"]
        },
        "license": {"id": "Ferncove-Data-Grant-1", "text_sha256": license_sha},
        "take": {
            "take_uid": spec.take_uid,
            "quality": spec.quality,
            "recovered": false,
            "duration_s": duration_s,
            "rows": total_rows,
            "ticks": ticks,
            "world_id_included": false
        },
        "included": {
            "take": true, "take_meta": true, "quality_report": true,
            "world": false, "logs": false, "chat": false, "notes": false, "display_name": false
        },
        "redactions": {
            "removed_row_fields": ["name", "t", "note", "quality", "task", "goal_dir", "goal_dist"],
            "removed_meta_fields": ["player", "note", "notes", "session_id", "world_id", "started", "ended"],
            "player_entities_removed": true,
            "archive_paths_relative": true
        },
        "validation": {
            "passed": true, "errors": 0, "warnings": 0, "duration_s": duration_s,
            "view_pct": view_pct, "cube_pct": cube_pct, "view_state_pct": 100.0,
            "dropped": 0, "state_errors": 0, "write_errors": 0, "bytes": bytes
        },
        "files": listed
    });
    files.insert("manifest.json".into(), serde_json::to_vec_pretty(&manifest)?);
    Ok(files)
}

/// Parse manifest.json from a files map.
pub fn manifest_of(files: &BTreeMap<String, Vec<u8>>) -> Result<Value> {
    let bytes = files.get("manifest.json").context("manifest.json missing")?;
    Ok(serde_json::from_slice(bytes)?)
}

/// Replace manifest.json with the value (pretty-encoded).
pub fn set_manifest(files: &mut BTreeMap<String, Vec<u8>>, manifest: &Value) -> Result<()> {
    files.insert("manifest.json".into(), serde_json::to_vec_pretty(manifest)?);
    Ok(())
}

/// Rewrite manifest.files[] to match the current payload files (used by tests
/// that need a bundle whose hashes are valid after editing a payload file).
pub fn reencode_manifest_files(files: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    let mut manifest = manifest_of(files)?;
    let mut listed = Vec::new();
    for (path, bytes) in files.iter() {
        if path == "manifest.json" {
            continue;
        }
        listed.push(json!({
            "path": path,
            "bytes": bytes.len() as u64,
            "sha256": sha256_hex(bytes)
        }));
    }
    manifest["files"] = Value::Array(listed);
    set_manifest(files, &manifest)
}

/// Refresh the shard byte totals in `validation/report.json` and
/// `manifest.validation` after a test edits row payloads, then re-hash the
/// manifest file list. Durations, row counts and ticks are left unchanged.
pub fn refresh_byte_summaries(files: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    let bytes: u64 = files
        .iter()
        .filter(|(path, _)| path.starts_with("take/") && path.ends_with(".jsonl"))
        .map(|(_, data)| data.len() as u64)
        .sum();
    let report_bytes = files
        .get("validation/report.json")
        .context("validation/report.json missing")?
        .clone();
    let mut report: Value = serde_json::from_slice(&report_bytes)?;
    let obj = report
        .as_object_mut()
        .context("validation/report.json is not an object")?;
    obj.insert("bytes".into(), json!(bytes));
    files.insert(
        "validation/report.json".into(),
        serde_json::to_vec_pretty(&report)?,
    );
    let mut manifest = manifest_of(files)?;
    if let Some(val) = manifest.get_mut("validation").and_then(Value::as_object_mut) {
        val.insert("bytes".into(), json!(bytes));
    }
    set_manifest(files, &manifest)?;
    reencode_manifest_files(files)
}

/// Edit one JSONL row across the fixture shards, then return whether the
/// target row was found. The callback gets the parsed row value.
pub fn edit_rows<F: FnMut(&mut Value)>(
    files: &mut BTreeMap<String, Vec<u8>>,
    mut f: F,
) -> Result<()> {
    for shard in ["take/000001.jsonl", "take/000002.jsonl"] {
        let Some(bytes) = files.get(shard) else {
            continue;
        };
        let text = String::from_utf8(bytes.clone())?;
        let mut out = Vec::new();
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let mut v: Value = serde_json::from_str(line)?;
            f(&mut v);
            out.extend_from_slice(&serde_json::to_vec(&v)?);
            out.push(b'\n');
        }
        files.insert(shard.into(), out);
    }
    Ok(())
}

/// Edit only one row (1-based tick) in a fixture's shards.
pub fn edit_row_at<F: FnMut(&mut Value)>(
    files: &mut BTreeMap<String, Vec<u8>>,
    target_tick: u64,
    mut f: F,
) -> Result<bool> {
    let mut found = false;
    edit_rows(files, |row| {
        if row.get("tick").and_then(Value::as_u64) == Some(target_tick) {
            f(row);
            found = true;
        }
    })?;
    Ok(found)
}

/// Re-serialize an edited row sequence back into the two fixture shards,
/// keeping ticks and bytes in sync (used after inserting/removing rows).
pub fn rewrite_shards_from_rows(files: &mut BTreeMap<String, Vec<u8>>, rows: &[Value]) -> Result<()> {
    let split = rows.len() / 2;
    let encode = |slice: &[Value]| -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for r in slice {
            out.extend_from_slice(&serde_json::to_vec(r)?);
            out.push(b'\n');
        }
        Ok(out)
    };
    files.insert("take/000001.jsonl".into(), encode(&rows[..split])?);
    files.insert("take/000002.jsonl".into(), encode(&rows[split..])?);
    Ok(())
}

pub fn write_folder(files: &BTreeMap<String, Vec<u8>>, dir: &Path) -> Result<()> {
    for (rel, bytes) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, bytes)?;
    }
    Ok(())
}

/// Write a ZIP deterministically. `manifest_first` controls entry order;
/// `write_sidecar` writes `<zip>.sha256` with the collector's format.
pub fn write_zip(
    files: &BTreeMap<String, Vec<u8>>,
    zip_path: &Path,
    manifest_first: bool,
    write_sidecar: bool,
) -> Result<String> {
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let f = fs::File::create(zip_path)?;
    let mut zw = ZipWriter::new(f);
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    let mut names: Vec<&String> = files.keys().collect();
    if let Some(pos) = names.iter().position(|n| *n == "manifest.json") {
        let m = names.remove(pos);
        if manifest_first {
            names.insert(0, m);
        } else {
            names.push(m);
        }
    }
    for name in names {
        zw.start_file(name.as_str(), opts)?;
        zw.write_all(&files[name])?;
    }
    let file = zw.finish()?;
    file.sync_all()?;
    drop(file);
    let (_, sha) = sha256_file(zip_path)?;
    if write_sidecar {
        let sib = sibling_path(zip_path);
        let fname = zip_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        fs::write(sib, format!("{sha}  {fname}\n"))?;
    }
    Ok(sha)
}

pub fn sibling_path(zip_path: &Path) -> PathBuf {
    let mut os = zip_path.as_os_str().to_os_string();
    os.push(".sha256");
    PathBuf::from(os)
}
