use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::model::{
    atomic_write_json, now_secs, SessionRecord, ValidationSummary,
};
use crate::paths::{BundlePaths, DataPaths};
use crate::validate::{self, Report};
use crate::world::World;

#[derive(Clone, Debug)]
pub struct RecoveredTake {
    pub session: SessionRecord,
    pub report: Option<Report>,
    pub error: Option<String>,
}

pub fn read_meta_value(take_dir: &Path) -> Value {
    let path = take_dir.join("meta.json");
    match fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    }
}

pub fn write_meta_value(take_dir: &Path, value: &Value) -> Result<()> {
    atomic_write_json(&take_dir.join("meta.json"), value)?;
    Ok(())
}

pub fn tag_take(take_dir: &Path, quality: &str, source: &str) -> Result<()> {
    let mut meta = read_meta_value(take_dir);
    if let Some(o) = meta.as_object_mut() {
        o.insert("quality".into(), json!(quality));
        o.insert("quality_source".into(), json!(source));
        o.insert("finalized".into(), json!(true));
    }
    write_meta_value(take_dir, &meta)
}

pub fn needs_repair(take_dir: &Path) -> bool {
    let meta = read_meta_value(take_dir);
    let finalized = meta.get("finalized").and_then(|v| v.as_bool()) == Some(true);
    if !finalized {
        return true;
    }
    fs::read_dir(take_dir)
        .map(|d| {
            d.flatten().any(|e| {
                e.file_name().to_string_lossy().ends_with(".jsonl.tmp")
            })
        })
        .unwrap_or(true)
}

fn meta_str(meta: &Value, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn meta_u64(meta: &Value, key: &str) -> Option<u64> {
    meta.get(key).and_then(|v| v.as_u64())
}

fn meta_bool(meta: &Value, key: &str) -> Option<bool> {
    meta.get(key).and_then(|v| v.as_bool())
}

fn truncate_partial(path: &Path) -> Result<bool> {
    let mut f = fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut buf = vec![0u8; len as usize];
    f.read_exact(&mut buf)?;
    let Some(pos) = buf.iter().rposition(|b| *b == b'\n') else {
        return Ok(false);
    };
    let keep = pos + 1;
    if keep < buf.len() {
        let mut w = fs::OpenOptions::new().write(true).open(path)?;
        w.set_len(keep as u64)?;
        w.flush()?;
    }
    Ok(true)
}

/// Repair one take without changing any row.  Complete lines survive; a torn
/// final line is dropped.  The original meta is kept as meta.pre-recovery.json.
pub fn repair_take(take_dir: &Path) -> Result<()> {
    if !take_dir.is_dir() {
        anyhow::bail!("take directory is missing: {}", take_dir.display());
    }
    let mut tmps = Vec::new();
    for entry in fs::read_dir(take_dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".jsonl.tmp") {
            tmps.push(path);
        }
    }
    for tmp in tmps {
        let final_path = PathBuf::from(tmp.to_string_lossy().trim_end_matches(".tmp"));
        if !truncate_partial(&tmp)? {
            let corrupt = tmp.with_extension("corrupt");
            let _ = fs::rename(&tmp, &corrupt);
            continue;
        }
        if final_path.exists() {
            let corrupt = tmp.with_extension("corrupt");
            let _ = fs::rename(&tmp, &corrupt);
        } else {
            fs::rename(&tmp, &final_path)
                .with_context(|| format!("rename {} -> {}", tmp.display(), final_path.display()))?;
        }
    }

    let meta_path = take_dir.join("meta.json");
    let old_meta = read_meta_value(take_dir);
    if meta_path.exists() {
        let backup = take_dir.join("meta.pre-recovery.json");
        if !backup.exists() {
            let _ = fs::copy(&meta_path, &backup);
        }
    }

    let mut shards = Vec::new();
    for entry in fs::read_dir(take_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            shards.push(path);
        }
    }
    shards.sort();
    if shards.is_empty() {
        anyhow::bail!("no complete .jsonl shards in {}", take_dir.display());
    }

    let mut rows = 0u64;
    let mut max_tick = 0u64;
    let mut first_t = None;
    let mut last_t = None;
    for shard in &shards {
        let f = fs::File::open(shard)?;
        let reader = BufReader::new(f);
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            rows += 1;
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if let Some(tick) = v.get("tick").and_then(|x| x.as_u64()) {
                    max_tick = max_tick.max(tick);
                }
                if first_t.is_none() {
                    first_t = v.get("t").and_then(|x| x.as_u64());
                }
                if let Some(t) = v.get("t").and_then(|x| x.as_u64()) {
                    last_t = Some(t);
                }
            }
        }
    }
    let ticks = max_tick.max(rows);
    let started = meta_u64(&old_meta, "started").or(first_t).unwrap_or_else(now_secs);
    let ended = meta_u64(&old_meta, "ended").or(last_t).unwrap_or_else(now_secs);
    let quality = meta_str(&old_meta, "quality").unwrap_or_else(|| "untagged".into());
    let mut out = old_meta.clone();
    let obj = out
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("meta.json is not an object"))?;
    obj.insert("v".into(), json!(2));
    obj.insert("schema".into(), json!(2));
    obj.insert("finalized".into(), json!(true));
    obj.insert("recovered".into(), json!(true));
    obj.insert("stop_reason".into(), json!("crash_recovered"));
    obj.insert("ticks".into(), json!(ticks));
    obj.insert("shards".into(), json!(shards.len()));
    obj.insert("started".into(), json!(started));
    obj.insert("ended".into(), json!(ended));
    if !obj.contains_key("quality") {
        obj.insert("quality".into(), json!(quality));
    }
    if !obj.contains_key("dropped") {
        obj.insert("dropped".into(), json!(0));
    }
    if !obj.contains_key("state_errors") {
        obj.insert("state_errors".into(), json!(0));
    }
    if !obj.contains_key("write_errors") {
        obj.insert("write_errors".into(), json!(0));
    }
    if !obj.contains_key("tick_hz") {
        obj.insert("tick_hz".into(), json!(20));
    }
    write_meta_value(take_dir, &out)?;
    Ok(())
}

fn session_for_take(
    world: &World,
    take: &Path,
    meta: &Value,
    report: &Report,
    recovered: bool,
) -> Result<SessionRecord> {
    let rel = world.relative_take_dir(take)?;
    let take_uid = meta_str(meta, "take_uid")
        .unwrap_or_else(|| crate::model::new_id("take"));
    let session_id = meta_str(meta, "session_id")
        .unwrap_or_else(|| crate::model::new_id("ses"));
    let player = meta_str(meta, "player").unwrap_or_else(|| "unknown".into());
    let mut s = SessionRecord {
        session_id,
        world_id: world.meta.world_id.clone(),
        take_uid,
        player,
        note: meta_str(meta, "note").unwrap_or_default(),
        index: 0,
        state: if recovered { "recovered".into() } else { "saved".into() },
        started_at: meta_u64(meta, "started").unwrap_or_else(now_secs),
        ended_at: meta_u64(meta, "ended").unwrap_or_else(now_secs),
        take_dir: Some(rel),
        quality: meta_str(meta, "quality").unwrap_or_else(|| report.quality.clone()),
        ticks: report.ticks,
        duration_s: report.duration_s,
        recovered,
        validation: Some(report.summary()),
        exports: Vec::new(),
        error: None,
        ..SessionRecord::default()
    };
    if s.take_dir.is_some() {
        s.state = if report.usable() { s.state } else { "review".into() };
    }
    Ok(s)
}

pub fn recover_world(
    bundle: &BundlePaths,
    world: &World,
    data_dir: &DataPaths,
) -> Vec<RecoveredTake> {
    let mut out = Vec::new();
    let mut known: Vec<String> = SessionRecord::load_all(&data_dir.root)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.take_dir)
        .collect();
    let root = world.dir.join("recordings");
    if !root.is_dir() {
        return out;
    }
    let players = match fs::read_dir(&root) {
        Ok(p) => p,
        Err(e) => {
            return vec![RecoveredTake {
                session: SessionRecord::default(),
                report: None,
                error: Some(format!("list recordings: {e}")),
            }];
        }
    };
    for player_entry in players.flatten() {
        if !player_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let player_dir = player_entry.path();
        let takes = match fs::read_dir(&player_dir) {
            Ok(t) => t,
            Err(_) => continue,
        };
        for take_entry in takes.flatten() {
            if !take_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let take = take_entry.path();
            let rel = match world.relative_take_dir(&take) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let meta = read_meta_value(&take);
            let needs = take
                .read_dir()
                .map(|d| {
                    d.flatten().any(|e| {
                        e.file_name().to_string_lossy().ends_with(".jsonl.tmp")
                    })
                })
                .unwrap_or(false)
                || meta_bool(&meta, "finalized") != Some(true);
            if !needs && known.contains(&rel) {
                continue;
            }
            match repair_take(&take).and_then(|_| {
                let report = validate::run_check(bundle, &take)?;
                let meta = read_meta_value(&take);
                if report.usable()
                    && meta_str(&meta, "quality").as_deref() != Some("bad")
                    && meta_str(&meta, "quality").as_deref() != Some("good")
                {
                    let mut m = meta.clone();
                    if let Some(o) = m.as_object_mut() {
                        o.insert("quality".into(), json!("good"));
                        o.insert("quality_source".into(), json!("collector_recovery"));
                    }
                    write_meta_value(&take, &m)?;
                }
                let meta = read_meta_value(&take);
                let session = session_for_take(world, &take, &meta, &report, true)?;
                session.save(&data_dir.root)?;
                known.push(rel.clone());
                Ok(RecoveredTake {
                    session,
                    report: Some(report),
                    error: None,
                })
            }) {
                Ok(r) => out.push(r),
                Err(e) => {
                    let session = SessionRecord {
                        take_dir: Some(rel.clone()),
                        world_id: world.meta.world_id.clone(),
                        state: "review".into(),
                        recovered: true,
                        error: Some(format!("{e:#}")),
                        ..SessionRecord::default()
                    };
                    let _ = session.save(&data_dir.root);
                    out.push(RecoveredTake {
                        session,
                        report: None,
                        error: Some(format!("{e:#}")),
                    });
                    known.push(rel);
                }
            }
        }
    }
    out
}

pub fn summary(report: &Report) -> ValidationSummary {
    report.summary()
}
