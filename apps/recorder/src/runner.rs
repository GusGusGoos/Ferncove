use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::control::{self, Response, Status};
use crate::model::{atomic_write, SessionRecord};
use crate::paths::{BundlePaths, DataPaths};
use crate::process;
use crate::world::World;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunStage {
    ServerStarting,
    ClientStarting,
    Recording,
    Failed,
}

#[derive(Clone, Debug)]
pub enum RunEvent {
    Tick,
    Recording(Status),
    ClientExited,
    ServerExited,
    Failed(String),
}

#[derive(Clone, Debug)]
pub enum StopEvent {
    InProgress(String),
    Ready(StopOutcome),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct StopOutcome {
    pub take_dir: Option<PathBuf>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum StopStage {
    SaveCommand,
    CloseClient,
    Shutdown,
    WaitServer,
    Done,
}

pub struct Runner {
    pub bundle: BundlePaths,
    pub data: DataPaths,
    pub world: World,
    pub session: SessionRecord,
    pub port: u16,
    pub server: Child,
    pub client: Option<Child>,
    pub server_log: PathBuf,
    pub client_log: PathBuf,
    pub server_conf: PathBuf,
    pub client_conf: PathBuf,
    pub new_world: bool,
    pub stage: RunStage,
    pub started: Instant,
    status: Option<Status>,
    stop_stage: Option<StopStage>,
    stop_command: Option<String>,
    stop_deadline: Option<Instant>,
    shutdown_sent: bool,
    take_dir_hint: Option<PathBuf>,
    client_close_requested: bool,
    stop_error: Option<String>,
    recording_saved: bool,
    log_listening: process::LogMatcher,
    log_regen: process::LogMatcher,
}

impl Runner {
    pub fn start(
        bundle: BundlePaths,
        data: DataPaths,
        world: World,
        mut session: SessionRecord,
        new_world: bool,
    ) -> Result<Self> {
        let port = process::free_udp_port()?;
        let server_conf = data.config.join(format!("server-{}.conf", session.session_id));
        let client_conf = data.config.join("client.conf");
        fs::write(&server_conf, world.server_conf(port, &session.player))
            .with_context(|| format!("write {}", server_conf.display()))?;
        ensure_client_conf(&client_conf, &world)?;
        let server_log = data.logs.join(format!("server-{}.log", session.session_id));
        let client_log = data.logs.join(format!("client-{}.log", session.session_id));
        world.write_session_control(&session)?;
        let server = process::spawn_server(&bundle, &server_conf, &world.dir, &server_log)?;
        session.server_pid = Some(server.id());
        session.state = "starting".into();
        let _ = session.save(&data.root);
        Ok(Self {
            bundle,
            data,
            world,
            session,
            port,
            server,
            client: None,
            server_log,
            client_log,
            server_conf,
            client_conf,
            new_world,
            stage: RunStage::ServerStarting,
            started: Instant::now(),
            status: None,
            stop_stage: None,
            stop_command: None,
            stop_deadline: None,
            shutdown_sent: false,
            take_dir_hint: None,
            client_close_requested: false,
            stop_error: None,
            recording_saved: false,
            log_listening: process::LogMatcher::new("listening on"),
            log_regen: process::LogMatcher::new("Completed regeneration"),
        })
    }

    pub fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.status
            .as_ref()
            .and_then(|s| s.recorder.as_ref())
            .map(|r| r.ticks as f64 / 20.0)
            .unwrap_or_else(|| self.started.elapsed().as_secs_f64())
    }

    pub fn poll(&mut self) -> RunEvent {
        if let Some(c) = self.client.as_mut() {
            if let Ok(Some(_)) = c.try_wait() {
                return RunEvent::ClientExited;
            }
        }
        if let Ok(Some(_)) = self.server.try_wait() {
            return RunEvent::ServerExited;
        }
        if self.stage == RunStage::Failed {
            return RunEvent::Tick;
        }
        match self.stage {
            RunStage::ServerStarting => {
                let listening = self.log_listening.check(&self.server_log);
                let regen_done = !self.new_world || self.log_regen.check(&self.server_log);
                if listening && regen_done {
                    match process::spawn_client(
                        &self.bundle,
                        &self.client_conf,
                        self.port,
                        &self.session.player,
                        &self.client_log,
                    ) {
                        Ok(child) => {
                            self.session.client_pid = Some(child.id());
                            self.session.state = "starting".into();
                            let _ = self.session.save(&self.data.root);
                            self.client = Some(child);
                            self.stage = RunStage::ClientStarting;
                        }
                        Err(e) => {
                            self.stage = RunStage::Failed;
                            return RunEvent::Failed(format!("{e:#}"));
                        }
                    }
                } else if self.started.elapsed() > Duration::from_secs(180) {
                    self.stage = RunStage::Failed;
                    return RunEvent::Failed(format!(
                        "the server did not become ready.\n{}",
                        process::tail(&self.server_log, 4000)
                    ));
                }
            }
            RunStage::ClientStarting | RunStage::Recording => {
                match control::read_status(&self.world.dir) {
                    Ok(Some(status)) => {
                        self.status = Some(status.clone());
                        if !status.matches(&self.session.session_id, &self.session.take_uid) {
                            if self.started.elapsed() > Duration::from_secs(30) {
                                self.stage = RunStage::Failed;
                                return RunEvent::Failed(
                                    "the recorder status belongs to a different session".into(),
                                );
                            }
                        } else if status.phase == "error" {
                            let msg = status
                                .errors
                                .as_ref()
                                .map(|e| e.join("; "))
                                .unwrap_or_else(|| "recorder reported an error".into());
                            self.stage = RunStage::Failed;
                            return RunEvent::Failed(msg);
                        } else if status.recording() {
                            self.stage = RunStage::Recording;
                            if !self.recording_saved {
                                self.recording_saved = true;
                                self.session.state = "recording".into();
                                let _ = self.session.save(&self.data.root);
                            }
                            if let Some(r) = &status.recorder {
                                if let Some(rel) = &r.take_dir {
                                    if let Ok(p) = safe_take_path(&self.world.dir, rel) {
                                        self.take_dir_hint = Some(p);
                                    }
                                }
                            }
                            return RunEvent::Recording(status);
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {}
                }
                if self.started.elapsed() > Duration::from_secs(180) {
                    self.stage = RunStage::Failed;
                    return RunEvent::Failed(format!(
                        "the recorder did not start.\n{}",
                        process::tail(&self.client_log, 4000)
                    ));
                }
            }
            RunStage::Failed => {}
        }
        RunEvent::Tick
    }

    pub fn begin_stop(&mut self) -> Result<()> {
        if self.stop_stage.is_some() {
            return Ok(());
        }
        if self.client.is_some() {
            let id = control::new_command_id("stop");
            match control::write_command(
                &self.world.dir,
                &id,
                &self.session.session_id,
                "save_stop",
                Some(&self.session.take_uid),
                Some("good"),
                Some("collector_stop"),
            ) {
                Ok(()) => {
                    self.stop_command = Some(id);
                    self.stop_stage = Some(StopStage::SaveCommand);
                    self.stop_deadline = Some(Instant::now() + Duration::from_secs(20));
                }
                Err(e) => {
                    // Still try a graceful client close; the recorder saves on
                    // player leave and on server shutdown. Never get stuck with
                    // no stop stage set.
                    self.stop_error = Some(format!(
                        "could not send the stop command ({e:#}); closing the game instead"
                    ));
                    self.request_client_close();
                    self.stop_stage = Some(StopStage::CloseClient);
                    self.stop_deadline = Some(Instant::now() + Duration::from_secs(10));
                }
            }
        } else {
            self.stop_stage = Some(StopStage::Shutdown);
            self.stop_deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        Ok(())
    }

    pub fn poll_stop(&mut self) -> StopEvent {
        let Some(stage) = self.stop_stage.clone() else {
            return StopEvent::Failed("stop was not started".into());
        };
        match stage {
            StopStage::SaveCommand => {
                let mut saved = false;
                if let Ok(Some(status)) = control::read_status(&self.world.dir) {
                    if status.matches(&self.session.session_id, &self.session.take_uid) {
                        if let Some(r) = &status.recorder {
                            if !r.active && r.finalized {
                                saved = true;
                                if let Some(rel) = &r.take_dir {
                                    if let Ok(p) = safe_take_path(&self.world.dir, rel) {
                                        self.take_dir_hint = Some(p);
                                    }
                                }
                            }
                        }
                        self.status = Some(status);
                    }
                }
                if let Some(id) = &self.stop_command {
                    if let Ok(Some(resp)) = control::read_response(&self.world.dir) {
                        if resp.id == *id {
                            if let Some(r) = &resp.recorder {
                                if !r.active {
                                    saved = true;
                                }
                                if let Some(rel) = &r.take_dir {
                                    if let Ok(p) = safe_take_path(&self.world.dir, rel) {
                                        self.take_dir_hint = Some(p);
                                    }
                                }
                            }
                            if !resp.ok {
                                self.stop_error = resp.error.clone();
                            }
                        }
                    }
                }
                if saved || self.stop_deadline.map(|d| Instant::now() > d).unwrap_or(false) {
                    self.request_client_close();
                    self.stop_stage = Some(StopStage::CloseClient);
                    self.stop_deadline = Some(Instant::now() + Duration::from_secs(10));
                }
                StopEvent::InProgress("Saving the take".into())
            }
            StopStage::CloseClient => {
                if let Some(c) = self.client.as_mut() {
                    match c.try_wait() {
                        Ok(Some(_)) => {
                            self.client = None;
                            self.send_shutdown();
                        }
                        Ok(None) => {}
                        Err(_) => {}
                    }
                } else {
                    self.send_shutdown();
                }
                if self.client.is_none() {
                    // send_shutdown was called
                } else if self.stop_deadline.map(|d| Instant::now() > d).unwrap_or(false) {
                    if let Some(c) = self.client.as_mut() {
                        process::kill_child(c);
                    }
                    self.client = None;
                    self.send_shutdown();
                }
                StopEvent::InProgress("Closing the game".into())
            }
            StopStage::Shutdown => {
                if self.stop_deadline.map(|d| Instant::now() > d).unwrap_or(false) {
                    process::kill_child(&mut self.server);
                    self.stop_error = Some("the server had to be stopped".into());
                    self.stop_stage = Some(StopStage::Done);
                    return self.finish();
                }
                if !self.shutdown_sent {
                    self.send_shutdown();
                }
                if self.stop_stage == Some(StopStage::Done) {
                    self.finish()
                } else {
                    StopEvent::InProgress("Shutting down the world".into())
                }
            }
            StopStage::WaitServer => {
                if let Ok(Some(_)) = self.server.try_wait() {
                    self.stop_stage = Some(StopStage::Done);
                    return self.finish();
                }
                if self.stop_deadline.map(|d| Instant::now() > d).unwrap_or(false) {
                    process::kill_child(&mut self.server);
                    self.stop_error = Some("the server had to be stopped".into());
                    self.stop_stage = Some(StopStage::Done);
                    return self.finish();
                }
                StopEvent::InProgress("Waiting for the take to finalize".into())
            }
            StopStage::Done => self.finish(),
        }
    }

    fn request_client_close(&mut self) {
        if self.client_close_requested {
            return;
        }
        self.client_close_requested = true;
        if let Some(c) = self.client.as_ref() {
            let _ = process::post_wm_close(c.id());
        }
    }

    fn send_shutdown(&mut self) {
        if self.shutdown_sent {
            return;
        }
        self.shutdown_sent = true;
        let id = control::new_command_id("shutdown");
        match control::write_command(
            &self.world.dir,
            &id,
            &self.session.session_id,
            "shutdown",
            Some(&self.session.take_uid),
            None,
            Some("collector_shutdown"),
        ) {
            Ok(()) => {
                self.stop_stage = Some(StopStage::WaitServer);
                self.stop_deadline = Some(Instant::now() + Duration::from_secs(30));
            }
            Err(e) => {
                // Never loop forever waiting for a command that was never sent.
                self.stop_error = Some(format!(
                    "the server had to be stopped ({e:#})"
                ));
                process::kill_child(&mut self.server);
                self.stop_stage = Some(StopStage::Done);
            }
        }
    }

    fn finish(&mut self) -> StopEvent {
        if self.take_dir_hint.is_none() {
            self.take_dir_hint = scan_newest_take(
                &self.world.dir,
                &self.session.player,
                self.session.started_at,
            );
        }
        StopEvent::Ready(StopOutcome {
            take_dir: self.take_dir_hint.clone(),
            error: self.stop_error.clone(),
        })
    }

    pub fn abort(&mut self) {
        if let Some(c) = self.client.as_mut() {
            process::kill_child(c);
            self.client = None;
        }
        process::kill_child(&mut self.server);
    }

    pub fn take_dir_hint(&self) -> Option<&Path> {
        self.take_dir_hint.as_deref()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if let Some(c) = self.client.as_mut() {
            let _ = c.try_wait();
            let _ = c.kill();
        }
        let _ = self.server.try_wait();
        let _ = self.server.kill();
    }
}

fn ensure_client_conf(path: &Path, world: &World) -> Result<()> {
    if !path.exists() {
        atomic_write(path, world.client_conf().as_bytes())?;
        return Ok(());
    }
    let text = fs::read_to_string(path)?;
    let mut out = String::new();
    let mut saw_pause = false;
    let mut saw_modding = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pause_on_focus_loss") {
            out.push_str("pause_on_focus_loss = false\n");
            saw_pause = true;
        } else if trimmed.starts_with("enable_client_modding") {
            out.push_str("enable_client_modding = false\n");
            saw_modding = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !saw_pause {
        out.push_str("pause_on_focus_loss = false\n");
    }
    if !saw_modding {
        out.push_str("enable_client_modding = false\n");
    }
    atomic_write(path, out.as_bytes())?;
    Ok(())
}

/// Strip Windows' `\\?\` verbatim prefix that `canonicalize()` adds, so paths
/// remain comparable and relocatable with the plain world directory paths.
pub fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if !rest.starts_with("UNC\\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

pub fn safe_take_path(world_dir: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.replace('\\', "/");
    if rel.contains("..") || rel.starts_with('/') || rel.contains(':') {
        anyhow::bail!("unsafe take path");
    }
    let p = world_dir.join(&rel);
    let root = world_dir.join("recordings");
    let canon_root = strip_verbatim(&root.canonicalize().unwrap_or(root));
    let canon = strip_verbatim(
        &p.canonicalize()
            .with_context(|| format!("resolve {}", p.display()))?,
    );
    if !canon.starts_with(&canon_root) {
        anyhow::bail!("take path escapes recordings/");
    }
    Ok(canon)
}

pub fn scan_newest_take(world_dir: &Path, player: &str, since: u64) -> Option<PathBuf> {
    let root = world_dir.join("recordings").join(player);
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in fs::read_dir(root).ok()?.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let p = entry.path();
        if !p.join("meta.json").is_file() {
            continue;
        }
        let modified = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if modified + 10 < since {
            continue;
        }
        if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
            best = Some((modified, p));
        }
    }
    best.map(|(_, p)| p)
}

pub fn read_response_for(runner: &Runner, id: &str) -> Option<Response> {
    control::read_response(&runner.world.dir)
        .ok()
        .flatten()
        .filter(|r| r.id == id)
}

pub fn meta_path(take: &Path) -> PathBuf {
    take.join("meta.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_only_touches_drive_paths() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\data\world")),
            PathBuf::from(r"C:\data\world")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"C:\data\world")),
            PathBuf::from(r"C:\data\world")
        );
    }
}
