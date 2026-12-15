use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{atomic_write_json, now_secs};

pub const POLL: Duration = Duration::from_millis(200);
pub const STATUS_WAIT: Duration = Duration::from_secs(240);
pub const STOP_WAIT: Duration = Duration::from_secs(30);
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct BridgeStatus {
    pub connected: bool,
    pub tick: u64,
    pub view_tick: u64,
    pub vox16_tick: u64,
    pub errors: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RecorderState {
    pub active: bool,
    pub take: Option<String>,
    pub take_uid: Option<String>,
    pub session_id: Option<String>,
    pub note: Option<String>,
    pub quality: String,
    pub quality_source: Option<String>,
    pub ticks: u64,
    pub dropped: u64,
    pub shards: u64,
    pub state_errors: u64,
    pub write_errors: u64,
    pub started: u64,
    pub ended: u64,
    pub finalized: bool,
    pub stop_reason: Option<String>,
    pub recovered: bool,
    pub take_dir: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LastCommand {
    pub id: String,
    pub cmd: String,
    pub ok: bool,
    pub code: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Status {
    pub schema: u32,
    pub protocol: u32,
    pub collector_version: String,
    pub recorder_schema: u32,
    pub session_id: Option<String>,
    pub take_uid: Option<String>,
    pub phase: String,
    pub server_ready: bool,
    pub player: Option<String>,
    pub player_connected: bool,
    pub bridge: Option<BridgeStatus>,
    pub recorder: Option<RecorderState>,
    pub last_command: Option<LastCommand>,
    pub errors: Option<Vec<String>>,
    pub updated: u64,
}

impl Status {
    pub fn matches(&self, session_id: &str, take_uid: &str) -> bool {
        self.session_id.as_deref() == Some(session_id)
            && self.take_uid.as_deref() == Some(take_uid)
    }

    pub fn recording(&self) -> bool {
        self.phase == "recording"
            && self.recorder.as_ref().map(|r| r.active).unwrap_or(false)
    }

    pub fn saved(&self) -> bool {
        self.recorder
            .as_ref()
            .map(|r| !r.active && r.finalized)
            .unwrap_or(false)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Response {
    pub v: u32,
    pub id: String,
    pub session_id: Option<String>,
    pub ok: bool,
    pub code: String,
    pub error: Option<String>,
    pub recorder: Option<RecorderState>,
}

#[derive(Serialize)]
struct Command<'a> {
    v: u32,
    id: &'a str,
    session_id: &'a str,
    cmd: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    take_uid: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

pub fn control_dir(world_dir: &Path) -> PathBuf {
    world_dir.join("miniagi_collector")
}

pub fn status_path(world_dir: &Path) -> PathBuf {
    control_dir(world_dir).join("status.json")
}

pub fn response_path(world_dir: &Path) -> PathBuf {
    control_dir(world_dir).join("response.json")
}

pub fn command_path(world_dir: &Path) -> PathBuf {
    control_dir(world_dir).join("command.json")
}

fn read_optional_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let value = serde_json::from_str(&text)
        .with_context(|| format!("parse {}", path.display()))?;
    Ok(Some(value))
}

pub fn read_status(world_dir: &Path) -> Result<Option<Status>> {
    read_optional_json(&status_path(world_dir))
}

pub fn read_response(world_dir: &Path) -> Result<Option<Response>> {
    read_optional_json(&response_path(world_dir))
}

pub fn write_command(
    world_dir: &Path,
    id: &str,
    session_id: &str,
    cmd: &str,
    take_uid: Option<&str>,
    quality: Option<&str>,
    reason: Option<&str>,
) -> Result<()> {
    let dir = control_dir(world_dir);
    fs::create_dir_all(&dir)?;
    let command = Command {
        v: 1,
        id,
        session_id,
        cmd,
        take_uid,
        quality,
        reason,
    };
    atomic_write_json(&command_path(world_dir), &command)?;
    Ok(())
}

pub fn new_command_id(kind: &str) -> String {
    format!("cmd_{}_{}", kind, &uuid::Uuid::new_v4().simple().to_string()[..12])
}

pub fn wait_status<F>(
    world_dir: &Path,
    timeout: Duration,
    mut predicate: F,
) -> Result<Status>
where
    F: FnMut(&Status) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last_err = None;
    while Instant::now() < deadline {
        match read_status(world_dir) {
            Ok(Some(s)) if predicate(&s) => return Ok(s),
            Ok(_) => {}
            Err(e) => last_err = Some(e),
        }
        std::thread::sleep(POLL);
    }
    match last_err {
        Some(e) => Err(anyhow::anyhow!("timed out waiting for status: {e:#}")),
        None => Err(anyhow::anyhow!("timed out waiting for status")),
    }
}

pub fn wait_response(
    world_dir: &Path,
    id: &str,
    timeout: Duration,
) -> Result<Response> {
    let deadline = Instant::now() + timeout;
    let mut last_err = None;
    while Instant::now() < deadline {
        match read_response(world_dir) {
            Ok(Some(r)) if r.id == id => return Ok(r),
            Ok(_) => {}
            Err(e) => last_err = Some(e),
        }
        std::thread::sleep(POLL);
    }
    match last_err {
        Some(e) => Err(anyhow::anyhow!("timed out waiting for response: {e:#}")),
        None => Err(anyhow::anyhow!("timed out waiting for response")),
    }
}

pub fn last_command_id(world_dir: &Path) -> Option<String> {
    read_status(world_dir)
        .ok()
        .flatten()
        .and_then(|s| s.last_command.map(|c| c.id))
}

pub fn stamp() -> u64 {
    now_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_status_and_response_are_none() {
        let dir = std::env::temp_dir().join(format!(
            "ferncove-control-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        assert!(read_status(&dir).unwrap().is_none());
        assert!(read_response(&dir).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_status_reports_parse_error() {
        let dir = std::env::temp_dir().join(format!(
            "ferncove-control-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(control_dir(&dir)).unwrap();
        fs::write(status_path(&dir), b"{not json").unwrap();
        let err = read_status(&dir).unwrap_err();
        assert!(format!("{err:#}").contains("parse"));
        let _ = fs::remove_dir_all(&dir);
    }
}
