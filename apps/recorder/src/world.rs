use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::json;

use crate::model::{
    atomic_write_json, new_id, now_secs, AppConfig, Profile, SessionRecord, WorldMeta,
};
use crate::COLLECTOR_PROTOCOL;

pub const ALLOWED_MODS: [&str; 4] = [
    "miniagi_agent",
    "miniagi_bridge",
    "miniagi_recorder",
    "miniagi_collector",
];

#[derive(Clone, Debug)]
pub struct World {
    pub dir: PathBuf,
    pub meta: WorldMeta,
}

impl World {
    pub fn create(data_dir: &Path, index: u32) -> Result<Self> {
        let seed = {
            let n = u128::from_le_bytes(*uuid::Uuid::new_v4().as_bytes());
            (n as u64) ^ ((n >> 64) as u64) ^ 0x9E37_79B9_7F4A_7C15
        };
        let meta = WorldMeta {
            world_id: new_id("w"),
            display_name: format!("World {index}"),
            seed,
            ..WorldMeta::default()
        };
        let dir = data_dir.join("worlds").join(&meta.world_id);
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(dir.join("miniagi_collector"))?;
        let world = Self { dir, meta };
        world.write_world_mt()?;
        world.save_meta()?;
        Ok(world)
    }

    pub fn open(data_dir: &Path, world_id: &str) -> Result<Self> {
        if world_id.is_empty()
            || !world_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            anyhow::bail!("invalid world id");
        }
        let dir = data_dir.join("worlds").join(world_id);
        let meta_path = dir.join("world.json");
        let mut meta: WorldMeta = crate::model::read_json(&meta_path)
            .with_context(|| format!("read world metadata {}", meta_path.display()))?;
        if meta.world_id.is_empty() {
            meta.world_id = world_id.to_string();
        }
        let world = Self { dir, meta };
        world.check_world_mt()?;
        Ok(world)
    }

    pub fn load_active(data_dir: &Path, cfg: &AppConfig) -> Result<Option<Self>> {
        if let Some(id) = &cfg.active_world_id {
            let dir = data_dir.join("worlds").join(id);
            if dir.join("world.json").is_file() {
                return Ok(Some(Self::open(data_dir, id)?));
            }
        }
        let worlds = data_dir.join("worlds");
        let mut best: Option<(u64, String)> = None;
        if worlds.is_dir() {
            for entry in fs::read_dir(&worlds)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let id = entry.file_name().to_string_lossy().to_string();
                let meta = entry.path().join("world.json");
                if let Ok(m) = crate::model::read_json::<WorldMeta>(&meta) {
                    if best.as_ref().map(|(t, _)| m.created_at > *t).unwrap_or(true) {
                        best = Some((m.created_at, id));
                    }
                }
            }
        }
        if let Some((_, id)) = best {
            return Ok(Some(Self::open(data_dir, &id)?));
        }
        Ok(None)
    }

    pub fn save_meta(&self) -> Result<()> {
        atomic_write_json(&self.dir.join("world.json"), &self.meta)?;
        Ok(())
    }

    fn write_world_mt(&self) -> Result<()> {
        let mut s = String::new();
        s.push_str("enable_damage = true\n");
        s.push_str("creative_mode = false\n");
        s.push_str("backend = sqlite3\n");
        s.push_str("player_backend = sqlite3\n");
        s.push_str("auth_backend = sqlite3\n");
        s.push_str("mod_storage_backend = sqlite3\n");
        s.push_str("gameid = mineclonia\n");
        s.push_str(&format!("world_name = {}\n", self.meta.world_id));
        for m in ALLOWED_MODS {
            s.push_str(&format!("load_mod_{m} = true\n"));
        }
        crate::model::atomic_write(&self.dir.join("world.mt"), s.as_bytes())?;
        Ok(())
    }

    pub fn check_world_mt(&self) -> Result<()> {
        let path = self.dir.join("world.mt");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("read {}", path.display()))?;
        let mut values = BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                values.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        if values.get("gameid").map(|s| s.as_str()) != Some("mineclonia") {
            anyhow::bail!("world is not a Mineclonia world");
        }
        for (k, v) in &values {
            if let Some(modname) = k.strip_prefix("load_mod_") {
                let on = v == "true" || v == "1" || v == "yes";
                if on && !ALLOWED_MODS.contains(&modname) {
                    anyhow::bail!(
                        "world enables unexpected mod {modname}; refusing to run a modified world"
                    );
                }
            }
        }
        let wm = self.dir.join("worldmods");
        if wm.is_dir() {
            if let Some(e) = fs::read_dir(&wm)?.next() {
                let e = e?;
                anyhow::bail!(
                    "world contains worldmods/{}; refusing to run a modified world",
                    e.file_name().to_string_lossy()
                );
            }
        }
        Ok(())
    }

    pub fn next_session(&mut self, profile: &Profile) -> Result<SessionRecord> {
        self.meta.session_counter = self.meta.session_counter.saturating_add(1);
        self.meta.last_played = now_secs();
        self.save_meta()?;
        let short: String = self
            .meta
            .world_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let session = SessionRecord {
            session_id: new_id("ses"),
            world_id: self.meta.world_id.clone(),
            take_uid: new_id("take"),
            player: profile.player_name.clone(),
            note: format!("w{}-s{:03}", short, self.meta.session_counter),
            index: self.meta.session_counter,
            state: "starting".into(),
            started_at: now_secs(),
            ..SessionRecord::default()
        };
        Ok(session)
    }

    pub fn write_session_control(&self, session: &SessionRecord) -> Result<()> {
        let dir = self.dir.join("miniagi_collector");
        fs::create_dir_all(&dir)?;
        let value = json!({
            "schema": 1,
            "protocol": COLLECTOR_PROTOCOL,
            "world_id": session.world_id,
            "session_id": session.session_id,
            "take_uid": session.take_uid,
            "player": session.player,
            "note": session.note,
            "auto_good_on_leave": true,
        });
        atomic_write_json(&dir.join("session.json"), &value)?;
        for name in ["command.json", "response.json", "status.json"] {
            let _ = fs::remove_file(dir.join(name));
        }
        Ok(())
    }

    pub fn server_conf(&self, port: u16, player: &str) -> String {
        format!(
            "bind_address = 127.0.0.1\n\
             port = {port}\n\
             server_announce = false\n\
             dedicated_server_step = 0.05\n\
             enable_damage = true\n\
             creative_mode = false\n\
             enable_client_modding = false\n\
             mg_name = singlenode\n\
             mcl_singlenode_mapgen = true\n\
             mcl_spawn_radius = 8\n\
             fixed_map_seed = {seed}\n\
             num_emerge_threads = 2\n\
             max_objects_per_block = 4096\n\
             miniagi_bridge.player_mode = true\n\
             miniagi_bridge.player_name = {player}\n\
             miniagi.recorder.quiet = true\n",
            seed = self.meta.seed,
            player = player
        )
    }

    pub fn client_conf(&self) -> String {
        "enable_sound = true\n\
         fullscreen = false\n\
         screen_w = 1280\n\
         screen_h = 720\n\
         fps_max = 60\n\
         viewing_range = 100\n\
         leaves_style = fancy\n\
         enable_client_modding = false\n\
         pause_on_focus_loss = false\n\
         3d_mode = none\n"
            .to_string()
    }

    pub fn recordings(&self, player: &str) -> PathBuf {
        self.dir.join("recordings").join(player)
    }

    pub fn take_path(&self, session: &SessionRecord) -> Option<PathBuf> {
        session.take_dir.as_ref().map(|d| self.dir.join(d))
    }

    pub fn relative_take_dir(&self, take: &Path) -> Result<String> {
        let take = crate::runner::strip_verbatim(
            &fs::canonicalize(take).unwrap_or_else(|_| take.to_path_buf()),
        );
        let base = crate::runner::strip_verbatim(
            &fs::canonicalize(&self.dir).unwrap_or_else(|_| self.dir.clone()),
        );
        let rel = take
            .strip_prefix(&base)
            .with_context(|| format!("{} is not inside the world", take.display()))?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        if !rel.starts_with("recordings/") {
            anyhow::bail!("take path is outside recordings/: {rel}");
        }
        if rel.contains("..") || !crate::model::is_safe_take_dir(&rel) {
            anyhow::bail!("take path contains ..");
        }
        Ok(rel)
    }
}

pub fn ensure_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).with_context(|| format!("create {}", path.display()))?;
    Ok(())
}
