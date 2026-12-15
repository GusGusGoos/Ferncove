use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::model::{
    atomic_write_json, is_safe_id, is_safe_take_dir, new_id, now_secs, SessionRecord,
    ValidationSummary,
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
    const CHUNK: u64 = 64 * 1024;
    let mut f = fs::File::open(path)?;
    let len = f.metadata()?.len();
    if len == 0 {
        return Ok(false);
    }
    let mut buf = vec![0u8; CHUNK.min(len) as usize];
    let mut pos = len;
    let mut keep = None;
    while pos > 0 {
        let n = CHUNK.min(pos) as usize;
        let start = pos - n as u64;
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut buf[..n])?;
        if let Some(idx) = buf[..n].iter().rposition(|&b| b == b'\n') {
            keep = Some(start + idx as u64 + 1);
            break;
        }
        pos = start;
    }
    drop(f);
    let Some(keep) = keep else {
        return Ok(false);
    };
    if keep < len {
        let w = fs::OpenOptions::new().write(true).open(path)?;
        w.set_len(keep)?;
        w.sync_all()?;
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
        let name = tmp.file_name().unwrap_or_default().to_string_lossy().to_string();
        let final_name = name.strip_suffix(".tmp").unwrap_or(&name);
        let final_path = tmp.with_file_name(final_name);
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

    #[derive(Deserialize, Default)]
    struct RowScan {
        #[serde(default)]
        tick: Option<Value>,
        #[serde(default)]
        t: Option<Value>,
    }

    let mut rows = 0u64;
    let mut max_tick = 0u64;
    let mut first_t = None;
    let mut last_t = None;
    let mut line = String::new();
    for shard in &shards {
        let f = fs::File::open(shard)?;
        let mut reader = BufReader::with_capacity(256 * 1024, f);
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            rows += 1;
            if let Ok(v) = serde_json::from_str::<RowScan>(trimmed) {
                if let Some(tick) = v.tick.as_ref().and_then(|x| x.as_u64()) {
                    max_tick = max_tick.max(tick);
                }
                if first_t.is_none() {
                    first_t = v.t.as_ref().and_then(|x| x.as_u64());
                }
                if let Some(t) = v.t.as_ref().and_then(|x| x.as_u64()) {
                    last_t = Some(t);
                }
            }
        }
    }
    let ticks = max_tick.max(rows);
    let started = meta_u64(&old_meta, "started")
        .filter(|v| *v != 0)
        .or(first_t)
        .unwrap_or_else(now_secs);
    let ended = meta_u64(&old_meta, "ended")
        .filter(|v| *v != 0)
        .or(last_t)
        .unwrap_or_else(now_secs);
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
    if !is_safe_take_dir(&rel) {
        anyhow::bail!("unsafe take directory: {rel}");
    }
    let meta_take_uid = meta_str(meta, "take_uid").filter(|s| !s.trim().is_empty());
    let meta_session_id = meta_str(meta, "session_id").filter(|s| is_safe_id(s));
    let take_uid = meta_take_uid
        .clone()
        .unwrap_or_else(|| crate::model::new_id("take"));
    let session_id = meta_session_id
        .clone()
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
    // Persist generated identities so re-exports and later validation read the
    // same take_uid/session_id instead of inventing new ones each time.  The
    // schema-2 `take` identity must agree with `take_uid`; older raw metadata
    // used the local folder name there.
    let meta_take_matches = meta
        .get("take")
        .and_then(Value::as_str)
        .map(|t| t == s.take_uid)
        .unwrap_or(false);
    if meta_take_uid.is_none() || meta_session_id.is_none() || !meta_take_matches {
        let mut updated = meta.clone();
        if let Some(o) = updated.as_object_mut() {
            if meta_take_uid.is_none() {
                o.insert("take_uid".into(), json!(s.take_uid));
            }
            if !meta_take_matches {
                o.insert("take".into(), json!(s.take_uid));
            }
            if meta_session_id.is_none() {
                o.insert("session_id".into(), json!(s.session_id));
            }
            write_meta_value(take, &updated)?;
        }
    }
    Ok(s)
}

pub fn recover_world(
    bundle: &BundlePaths,
    world: &World,
    data_dir: &DataPaths,
) -> Vec<RecoveredTake> {
    let sessions = SessionRecord::load_all(&data_dir.root).unwrap_or_default();
    recover_world_with_sessions(bundle, world, data_dir, &sessions)
}

pub fn recover_world_with_sessions(
    bundle: &BundlePaths,
    world: &World,
    data_dir: &DataPaths,
    sessions: &[SessionRecord],
) -> Vec<RecoveredTake> {
    let mut out = Vec::new();
    let mut known: HashSet<String> = sessions
        .iter()
        .filter(|s| s.world_id.is_empty() || s.world_id == world.meta.world_id)
        .filter_map(|s| s.take_dir.clone())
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
            let meta_session_id = meta_str(&meta, "session_id").filter(|s| is_safe_id(s));
            let meta_take_uid = meta_str(&meta, "take_uid");
            let existing = sessions.iter().find(|s| {
                s.take_dir.as_deref() == Some(rel.as_str())
                    && is_safe_id(&s.session_id)
                    && (s.world_id.is_empty() || s.world_id == world.meta.world_id)
            });
            let existing_id = existing.map(|s| s.session_id.clone());
            let existing_take_uid = existing.map(|s| s.take_uid.clone());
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
                let quality = meta_str(&meta, "quality").unwrap_or_default();
                if report.usable() && (quality.is_empty() || quality == "untagged") {
                    let mut m = meta.clone();
                    if let Some(o) = m.as_object_mut() {
                        o.insert("quality".into(), json!("good"));
                        o.insert("quality_source".into(), json!("collector_recovery"));
                    }
                    write_meta_value(&take, &m)?;
                }
                let meta = read_meta_value(&take);
                let mut session = session_for_take(world, &take, &meta, &report, true)?;
                // If an earlier recovery attempt saved an error record for
                // this take (meta has no IDs yet), reuse its IDs so the
                // successful recovery replaces that record instead of
                // creating a second session for the same take.
                if meta_session_id.is_none() {
                    if let Some(id) = &existing_id {
                        session.session_id = id.clone();
                    }
                }
                if meta_take_uid.is_none() {
                    if let Some(uid) = &existing_take_uid {
                        session.take_uid = uid.clone();
                    }
                }
                session.save(&data_dir.root)?;
                known.insert(rel.clone());
                Ok(RecoveredTake {
                    session,
                    report: Some(report),
                    error: None,
                })
            }) {
                Ok(r) => out.push(r),
                Err(e) => {
                    let session_id = meta_session_id
                        .clone()
                        .or_else(|| existing_id.clone())
                        .unwrap_or_else(|| new_id("ses"));
                    let take_uid = meta_take_uid
                        .clone()
                        .or_else(|| existing_take_uid.clone())
                        .unwrap_or_else(|| new_id("take"));
                    let session = SessionRecord {
                        session_id,
                        take_uid,
                        take_dir: Some(rel.clone()),
                        world_id: world.meta.world_id.clone(),
                        started_at: meta_u64(&meta, "started").unwrap_or_else(now_secs),
                        ended_at: meta_u64(&meta, "ended").unwrap_or_else(now_secs),
                        quality: meta_str(&meta, "quality")
                            .unwrap_or_else(|| "untagged".into()),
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
                    known.insert(rel);
                }
            }
        }
    }
    out
}

pub fn summary(report: &Report) -> ValidationSummary {
    report.summary()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::new_uuid;
    use crate::paths::DataPaths;
    use crate::world::World;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ferncove-session-{tag}-{}", new_uuid()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn truncate_partial_keeps_last_complete_line() {
        let dir = temp_dir("truncate");
        let path = dir.join("000001.jsonl.tmp");
        fs::write(&path, b"{\"tick\":1}\n{\"tick\":2}\n{\"tick\":3").unwrap();
        assert!(truncate_partial(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"tick\":1}\n{\"tick\":2}\n"
        );

        fs::write(&path, b"{\"tick\":1}\n{\"tick\":2}\n").unwrap();
        assert!(truncate_partial(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"tick\":1}\n{\"tick\":2}\n"
        );

        fs::write(&path, b"no newline at all").unwrap();
        assert!(!truncate_partial(&path).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "no newline at all");

        fs::write(&path, b"").unwrap();
        assert!(!truncate_partial(&path).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncate_partial_scans_across_chunk_boundaries() {
        let dir = temp_dir("truncate-large");
        let path = dir.join("000001.jsonl.tmp");
        let mut data = vec![b'a'; 200 * 1024];
        data[150 * 1024] = b'\n';
        data.extend_from_slice(b"torn tail without newline");
        fs::write(&path, &data).unwrap();
        assert!(truncate_partial(&path).unwrap());
        let len = fs::metadata(&path).unwrap().len();
        assert_eq!(len, 150 * 1024 + 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_take_truncates_torn_shard_and_finalizes_meta() {
        let dir = temp_dir("repair");
        fs::write(
            dir.join("meta.json"),
            br#"{"v":2,"schema":2,"take":"t1","started":100,"ended":0,"ticks":0,"shards":0,"quality":"untagged","finalized":false}"#,
        )
        .unwrap();
        fs::write(
            dir.join("000001.jsonl.tmp"),
            b"{\"tick\":1,\"t\":10}\n{\"tick\":2,\"t\":20}\n{\"tick\":3,\"t\":30",
        )
        .unwrap();
        repair_take(&dir).unwrap();
        assert!(!dir.join("000001.jsonl.tmp").exists());
        let shard = fs::read_to_string(dir.join("000001.jsonl")).unwrap();
        assert_eq!(shard.lines().count(), 2);
        let meta = read_meta_value(&dir);
        assert_eq!(meta["finalized"], json!(true));
        assert_eq!(meta["recovered"], json!(true));
        assert_eq!(meta["schema"], json!(2));
        assert_eq!(meta["ticks"], json!(2));
        assert_eq!(meta["shards"], json!(1));
        assert_eq!(meta["started"], json!(100));
        assert_eq!(meta["ended"], json!(20));
        assert_eq!(meta["quality"], json!("untagged"));
        assert!(dir.join("meta.pre-recovery.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recover_world_error_sessions_get_unique_safe_ids() {
        let dir = temp_dir("recover");
        let data = DataPaths::resolve(Some(dir.join("data"))).unwrap();
        let world = World::create(&data.root, 1).unwrap();
        let bundle = BundlePaths {
            root: dir.join("bundle"),
            luanti_root: dir.join("bundle").join("luanti"),
            luanti_exe: dir.join("bundle").join("luanti").join("bin").join("luanti.exe"),
            validator: dir.join("bundle").join("tools").join("ferncove.exe"),
            version_file: dir.join("bundle").join("VERSION.json"),
            mods_root: dir.join("bundle").join("luanti").join("mods"),
        };
        let mut ids = Vec::new();
        for name in ["bad-one", "bad-two"] {
            let take = world.dir.join("recordings").join("pilot-test").join(name);
            fs::create_dir_all(&take).unwrap();
            fs::write(
                take.join("meta.json"),
                br#"{"v":2,"schema":2,"take":"t","started":1,"finalized":false}"#,
            )
            .unwrap();
            let sessions = SessionRecord::load_all(&data.root).unwrap();
            let recovered: Vec<RecoveredTake> =
                recover_world_with_sessions(&bundle, &world, &data, &sessions);
            let fresh: Vec<_> = recovered
                .iter()
                .filter(|r| r.session.take_dir.as_deref().unwrap_or("").ends_with(name))
                .collect();
            assert_eq!(fresh.len(), 1);
            assert!(fresh[0].error.is_some());
            let session = &fresh[0].session;
            assert!(is_safe_id(&session.session_id));
            assert!(session.session_id.starts_with("ses_"));
            assert!(session.take_uid.starts_with("take_"));
            assert!(!session.session_id.is_empty());
            let saved = data
                .sessions
                .join(format!("{}.json", session.session_id));
            assert!(saved.is_file());
            ids.push(session.session_id.clone());
        }
        assert_ne!(ids[0], ids[1]);
        // Retrying an unfinalized take reuses its session ID instead of
        // leaving a trail of duplicate session records.
        let sessions = SessionRecord::load_all(&data.root).unwrap();
        assert_eq!(sessions.len(), 2);
        let recovered = recover_world_with_sessions(&bundle, &world, &data, &sessions);
        assert_eq!(recovered.len(), 2);
        let sessions_after = SessionRecord::load_all(&data.root).unwrap();
        assert_eq!(sessions_after.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
