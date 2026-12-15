use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{BUNDLE_FORMAT, COLLECTOR_PROTOCOL, RECORDER_SCHEMA};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn iso_utc(secs: u64, hour_precision: bool) -> String {
    let dt = DateTime::<Utc>::from_timestamp(secs as i64, 0).unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    if hour_precision {
        dt.format("%Y-%m-%dT%H:00Z").to_string()
    } else {
        dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
    }
}

pub fn new_id(prefix: &str) -> String {
    format!("{}_{}", prefix, uuid::Uuid::new_v4().simple())
}

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn new_player_name() -> String {
    let s = uuid::Uuid::new_v4().simple().to_string();
    format!("pilot-{}", &s[..6])
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("json")
    ));
    fs::write(&tmp, bytes)?;
    // Windows rename does not replace an existing file.
    if path.exists() {
        fs::remove_file(path)?;
    }
    fs::rename(&tmp, path)
}

pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    atomic_write(path, &bytes)
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> anyhow::Result<T> {
    let text = fs::read_to_string(path)?;
    let value = serde_json::from_str(&text)?;
    Ok(value)
}

pub fn sanitize_slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else if c.is_whitespace() {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    if out.is_empty() {
        "player".into()
    } else {
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub schema: u32,
    pub contributor_id: String,
    pub player_name: String,
    pub display_name: String,
    pub consent_version: String,
    pub consent_accepted_at: u64,
    pub created_at: u64,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            schema: 1,
            contributor_id: new_uuid(),
            player_name: new_player_name(),
            display_name: String::new(),
            consent_version: String::new(),
            consent_accepted_at: 0,
            created_at: now_secs(),
        }
    }
}

impl Profile {
    pub fn load_or_create(data_dir: &Path) -> anyhow::Result<Self> {
        let path = data_dir.join("profile.json");
        if path.exists() {
            let mut profile: Profile = read_json(&path)?;
            if profile.schema == 0 {
                profile.schema = 1;
            }
            if profile.contributor_id.is_empty() {
                profile.contributor_id = new_uuid();
            }
            if profile.player_name.is_empty() {
                profile.player_name = new_player_name();
            }
            return Ok(profile);
        }
        let profile = Profile::default();
        atomic_write_json(&path, &profile)?;
        Ok(profile)
    }

    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        atomic_write_json(&data_dir.join("profile.json"), self)?;
        Ok(())
    }

    pub fn accepted_consent(&self) -> bool {
        !self.consent_version.is_empty() && self.consent_accepted_at > 0
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema: u32,
    pub active_world_id: Option<String>,
    pub last_export_dir: Option<String>,
}

impl AppConfig {
    pub fn load(data_dir: &Path) -> anyhow::Result<Self> {
        let path = data_dir.join("config.json");
        if !path.exists() {
            return Ok(Self { schema: 1, ..Self::default() });
        }
        let mut cfg: AppConfig = read_json(&path)?;
        if cfg.schema == 0 {
            cfg.schema = 1;
        }
        Ok(cfg)
    }

    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        atomic_write_json(&data_dir.join("config.json"), self)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldMeta {
    pub schema: u32,
    pub world_id: String,
    pub display_name: String,
    pub created_at: u64,
    pub last_played: u64,
    pub seed: u64,
    pub session_counter: u32,
}

impl Default for WorldMeta {
    fn default() -> Self {
        Self {
            schema: 1,
            world_id: new_id("w"),
            display_name: "World 1".into(),
            created_at: now_secs(),
            last_played: 0,
            seed: 0,
            session_counter: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ValidationSummary {
    pub passed: bool,
    pub errors: u64,
    pub warnings: u64,
    pub rows: u64,
    pub ticks: u64,
    pub duration_s: f64,
    pub view_pct: f64,
    pub cube_pct: f64,
    pub view_state_pct: f64,
    pub dropped: u64,
    pub state_errors: u64,
    pub write_errors: u64,
    pub bytes: u64,
    pub quality: String,
    /// Local-only copy of the validator's warning messages. Never exported:
    /// bundle reports keep counts only.
    #[serde(default)]
    pub warning_lines: Vec<String>,
    /// Local-only copy of the validator's error messages. Never exported.
    #[serde(default)]
    pub error_lines: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportRecord {
    pub path: String,
    pub sha256: String,
    pub created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionRecord {
    pub schema: u32,
    pub session_id: String,
    pub world_id: String,
    pub take_uid: String,
    pub player: String,
    pub note: String,
    pub index: u32,
    /// starting, recording, stopping, saved, failed
    pub state: String,
    pub started_at: u64,
    pub ended_at: u64,
    /// Relative to the world directory: recordings/<player>/<take>
    pub take_dir: Option<String>,
    pub quality: String,
    pub ticks: u64,
    pub duration_s: f64,
    pub recovered: bool,
    pub validation: Option<ValidationSummary>,
    pub exports: Vec<ExportRecord>,
    pub error: Option<String>,
    pub server_pid: Option<u32>,
    pub client_pid: Option<u32>,
}

impl Default for SessionRecord {
    fn default() -> Self {
        Self {
            schema: 1,
            session_id: String::new(),
            world_id: String::new(),
            take_uid: String::new(),
            player: String::new(),
            note: String::new(),
            index: 0,
            state: "starting".into(),
            started_at: now_secs(),
            ended_at: 0,
            take_dir: None,
            quality: "untagged".into(),
            ticks: 0,
            duration_s: 0.0,
            recovered: false,
            validation: None,
            exports: Vec::new(),
            error: None,
            server_pid: None,
            client_pid: None,
        }
    }
}

impl SessionRecord {
    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        let dir = data_dir.join("sessions");
        fs::create_dir_all(&dir)?;
        atomic_write_json(&dir.join(format!("{}.json", self.session_id)), self)?;
        Ok(())
    }

    pub fn load_all(data_dir: &Path) -> anyhow::Result<Vec<Self>> {
        let dir = data_dir.join("sessions");
        let mut out = Vec::new();
        if !dir.exists() {
            return Ok(out);
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            match read_json::<SessionRecord>(&path) {
                Ok(s) => out.push(s),
                Err(e) => eprintln!("collector: skip {}: {e:#}", path.display()),
            }
        }
        out.sort_by_key(|s| s.started_at);
        out.reverse();
        Ok(out)
    }

    pub fn take_path(&self, world_dir: &Path) -> Option<std::path::PathBuf> {
        self.take_dir.as_ref().map(|d| world_dir.join(d))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionManifest {
    pub format: u32,
    pub release: String,
    pub luanti: String,
    pub mineclonia: String,
    pub collector_protocol: u32,
    pub recorder_schema: u32,
    pub bundle_format: u32,
    pub luanti_sha256: Option<String>,
    pub validator_sha256: Option<String>,
    pub collector_sha256: Option<String>,
    pub mods: BTreeMap<String, String>,
}

impl VersionManifest {
    pub fn expected(release: &str) -> Self {
        Self {
            format: 1,
            release: release.into(),
            luanti: crate::LUANTI_VERSION.into(),
            mineclonia: crate::MINECLONIA_VERSION.into(),
            collector_protocol: COLLECTOR_PROTOCOL,
            recorder_schema: RECORDER_SCHEMA,
            bundle_format: BUNDLE_FORMAT,
            luanti_sha256: None,
            validator_sha256: None,
            collector_sha256: None,
            mods: BTreeMap::new(),
        }
    }

    pub fn validate_versions(&self) -> anyhow::Result<()> {
        if self.format != 1 {
            anyhow::bail!("unsupported VERSION.json format {}", self.format);
        }
        if self.bundle_format != BUNDLE_FORMAT {
            anyhow::bail!(
                "bundle format {} (want {})",
                self.bundle_format,
                BUNDLE_FORMAT
            );
        }
        if self.release.trim().is_empty() {
            anyhow::bail!("VERSION.json is missing the release version");
        }
        if self.luanti != crate::LUANTI_VERSION {
            anyhow::bail!(
                "bundled Luanti version {} (want {})",
                self.luanti,
                crate::LUANTI_VERSION
            );
        }
        if self.mineclonia != crate::MINECLONIA_VERSION {
            anyhow::bail!(
                "bundled Mineclonia version {} (want {})",
                self.mineclonia,
                crate::MINECLONIA_VERSION
            );
        }
        if self.collector_protocol != COLLECTOR_PROTOCOL {
            anyhow::bail!(
                "collector protocol {} (want {})",
                self.collector_protocol,
                COLLECTOR_PROTOCOL
            );
        }
        if self.recorder_schema != RECORDER_SCHEMA {
            anyhow::bail!(
                "recorder schema {} (want {})",
                self.recorder_schema,
                RECORDER_SCHEMA
            );
        }
        Ok(())
    }
}
