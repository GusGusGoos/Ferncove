use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use anyhow::{Context, Result};
use eframe::egui;

use crate::bundle::{privacy_sha256, CONSENT_VERSION, PRIVACY};
use crate::control::Status;
use crate::export::{self, ExportOptions, ExportResult};
use crate::model::{now_secs, AppConfig, Profile, SessionRecord, VersionManifest};
use crate::paths::{BundlePaths, DataPaths};
use crate::process::{self, HotkeyHandle};
use crate::runner::{RunEvent, Runner, StopEvent, StopOutcome};
use crate::session;
use crate::validate::{self, Report};
use crate::world::World;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Name,
    Home,
    Running,
    Result,
    Library,
    Export,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Starting,
    Recording,
    Saving,
    Validating,
    Done,
    Error,
}

pub struct Core {
    pub bundle: BundlePaths,
    pub data: DataPaths,
    pub version: VersionManifest,
    pub profile: Profile,
    pub config: AppConfig,
    pub world: Option<World>,
    pub sessions: Vec<SessionRecord>,
    pub recovered_count: usize,
}

impl Core {
    pub fn load(
        bundle_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        skip_verify: bool,
    ) -> Result<Self> {
        let bundle = BundlePaths::resolve(bundle_dir)?;
        let version = bundle.verify(!skip_verify)?;
        let data = DataPaths::resolve(data_dir)?;
        let profile = Profile::load_or_create(&data.root)?;
        let config = AppConfig::load(&data.root)?;
        let mut core = Self {
            bundle,
            data,
            version,
            profile,
            config,
            world: None,
            sessions: Vec::new(),
            recovered_count: 0,
        };
        core.world = World::load_active(&core.data.root, &core.config)?;
        if let Some(w) = &core.world {
            if core.config.active_world_id.is_none() {
                core.config.active_world_id = Some(w.meta.world_id.clone());
                let _ = core.config.save(&core.data.root);
            }
        }
        core.sessions = SessionRecord::load_all(&core.data.root)?;
        core.orphan_cleanup();
        if let Some(world) = core.world.clone() {
            let recovered = session::recover_world_with_sessions(
                &core.bundle,
                &world,
                &core.data,
                &core.sessions,
            );
            if !recovered.is_empty() {
                core.recovered_count = recovered.len();
                core.sessions = SessionRecord::load_all(&core.data.root)?;
            }
        }
        // A session left in "saving" by a crash during validation can still
        // have a complete, finalized take on disk. Re-check that take instead
        // of discarding a perfectly usable recording.
        let bundle = core.bundle.clone();
        let data_root = core.data.root.clone();
        let mut requeued = 0usize;
        for s in core.sessions.iter_mut() {
            if s.state != "saving" || s.validation.is_some() {
                continue;
            }
            let Ok(world) = World::open(&data_root, &s.world_id) else {
                continue;
            };
            let Some(take) = s.take_path(&world.dir) else {
                continue;
            };
            if !take.is_dir() {
                continue;
            }
            if session::needs_repair(&take) && session::repair_take(&take).is_err() {
                continue;
            }
            let Ok(report) = validate::run_check(&bundle, &take) else {
                continue;
            };
            let mut summary = report.summary();
            let meta = session::read_meta_value(&take);
            if let Some(q) = meta.get("quality").and_then(|v| v.as_str()) {
                if !q.is_empty() {
                    s.quality = q.to_string();
                }
            }
            summary.quality = s.quality.clone();
            if let Some(rec) = meta.get("recovered").and_then(|v| v.as_bool()) {
                s.recovered = rec;
            }
            s.ticks = summary.ticks;
            s.duration_s = summary.duration_s;
            s.state = if summary.passed { "saved".into() } else { "review".into() };
            s.validation = Some(summary.clone());
            s.error = if summary.passed {
                None
            } else {
                Some("The recording was saved, but it did not pass the structural check.".into())
            };
            if s.ended_at == 0 {
                s.ended_at = now_secs();
            }
            if s.save(&data_root).is_ok() {
                requeued += 1;
            }
        }
        if requeued > 0 {
            core.recovered_count += requeued;
        }
        // Sessions left in an active state by a crash or force-kill that did
        // not produce a recoverable take are closed out so they show up
        // honestly as "Couldn't use" instead of staying in limbo.
        for s in core.sessions.iter_mut() {
            let active = matches!(
                s.state.as_str(),
                "starting" | "recording" | "stopping" | "saving"
            );
            if active && s.validation.is_none() {
                s.state = "failed".into();
                if s.ended_at == 0 {
                    s.ended_at = now_secs();
                }
                if s.error.is_none() {
                    s.error = Some(
                        "The session ended before it could be saved. Your world is safe."
                            .into(),
                    );
                }
                let _ = s.save(&core.data.root);
            }
        }
        Ok(core)
    }

    fn orphan_cleanup(&self) {
        let mut acted = false;
        for s in &self.sessions {
            if !matches!(s.state.as_str(), "starting" | "recording" | "stopping") {
                continue;
            }
            if let Some(pid) = s.server_pid {
                if process::pid_alive(pid) && process::is_our_luanti(pid, &self.bundle) {
                    acted = true;
                    if let Some(world) = self.world_for(&s.world_id) {
                        let id = crate::control::new_command_id("recover");
                        let _ = crate::control::write_command(
                            &world.dir,
                            &id,
                            &s.session_id,
                            "shutdown",
                            Some(&s.take_uid),
                            None,
                            Some("collector_recovery"),
                        );
                        let deadline = std::time::Instant::now() + Duration::from_secs(6);
                        while std::time::Instant::now() < deadline && process::pid_alive(pid) {
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                    if process::pid_alive(pid) {
                        acted = true;
                        let _ = process::terminate_pid(pid);
                    }
                }
            }
            if let Some(pid) = s.client_pid {
                if process::pid_alive(pid) && process::is_our_luanti(pid, &self.bundle) {
                    acted = true;
                    let _ = process::terminate_pid(pid);
                }
            }
        }
        if acted {
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    pub fn world_for(&self, world_id: &str) -> Option<World> {
        if let Some(w) = &self.world {
            if w.meta.world_id == world_id {
                return Some(w.clone());
            }
        }
        World::open(&self.data.root, world_id).ok()
    }

    pub fn create_world(&mut self) -> Result<World> {
        let index = world_count(&self.data) + 1;
        let world = World::create(&self.data.root, index)?;
        self.config.active_world_id = Some(world.meta.world_id.clone());
        self.config.save(&self.data.root)?;
        self.world = Some(world.clone());
        Ok(world)
    }

    pub fn start_session(&mut self) -> Result<Runner> {
        if self.world.is_none() {
            self.create_world()?;
        }
        let world = self
            .world
            .as_ref()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no active world"))?;
        let new_world = !world.dir.join("map.sqlite").exists();
        let session = self
            .world
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no active world"))?
            .next_session(&self.profile)?;
        self.store_session(&session)?;
        match Runner::start(
            self.bundle.clone(),
            self.data.clone(),
            world,
            session.clone(),
            new_world,
        ) {
            Ok(runner) => Ok(runner),
            Err(e) => {
                let mut failed = session;
                failed.state = "failed".into();
                failed.error = Some(format!("{e:#}"));
                let _ = self.store_session(&failed);
                Err(e)
            }
        }
    }

    pub fn store_session(&mut self, session: &SessionRecord) -> Result<()> {
        session.save(&self.data.root)?;
        if let Some(pos) = self.sessions.iter().position(|s| s.session_id == session.session_id) {
            self.sessions[pos] = session.clone();
        } else {
            // Keep the list ordered newest-first without re-sorting every save.
            let pos = self
                .sessions
                .partition_point(|s| s.started_at > session.started_at);
            self.sessions.insert(pos, session.clone());
        }
        Ok(())
    }

    pub fn session(&self, id: &str) -> Option<&SessionRecord> {
        self.sessions.iter().find(|s| s.session_id == id)
    }
}

fn world_count(data: &DataPaths) -> u32 {
    fs::read_dir(&data.worlds)
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().join("world.json").is_file())
                .count() as u32
        })
        .unwrap_or(0)
}

struct LockGuard {
    path: PathBuf,
    pid: u32,
}

fn lock_owner_alive(pid: u32) -> bool {
    if !process::pid_alive(pid) {
        return false;
    }
    #[cfg(windows)]
    {
        match process::process_image(pid) {
            Some(image) => {
                let name = image
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                name.contains("ferncove-recorder") || name.contains("ferncove_recorder")
            }
            None => false,
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

impl LockGuard {
    fn acquire(data: &DataPaths) -> Result<Self> {
        let path = data.lock();
        let pid = std::process::id();
        for _ in 0..4 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut f) => {
                    f.write_all(pid.to_string().as_bytes())?;
                    let _ = f.sync_all();
                    return Ok(Self { path, pid });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Some(old) = fs::read_to_string(&path)
                        .ok()
                        .and_then(|t| t.trim().parse::<u32>().ok())
                    {
                        if old != pid && lock_owner_alive(old) {
                            anyhow::bail!(
                                "Ferncove Recorder is already running (process {old}). Close it first."
                            );
                        }
                    }
                    let _ = fs::remove_file(&path);
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("create {}", path.display()));
                }
            }
        }
        anyhow::bail!("could not create lock file {}", path.display())
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(text) = fs::read_to_string(&self.path) {
            if text.trim() == self.pid.to_string() {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

#[derive(Clone, Debug)]
struct ValidationEvent {
    session: SessionRecord,
    report: Result<Report, String>,
    quality: String,
    recovered: bool,
    stop_error: Option<String>,
}

enum ExportEvent {
    Progress { stage: String, done: u64, total: u64 },
    Done(Result<ExportResult, String>),
}

pub struct ExportUi {
    pub session_id: String,
    pub stage: String,
    pub done: u64,
    pub total: u64,
    pub result: Option<ExportResult>,
    pub error: Option<String>,
}

pub struct App {
    pub core: Core,
    pub screen: Screen,
    pub phase: Phase,
    pub runner: Option<Runner>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub name_input: String,
    pub consent_checked: bool,
    pub export_consent: bool,
    pub export_dir_input: String,
    pub export_session: Option<String>,
    pub export_state: Option<ExportUi>,
    pub result_session: Option<String>,
    pub selected_session: Option<String>,
    pub confirm_new_world: bool,
    pub confirm_delete: Option<String>,
    pub stop_confirm: bool,
    pub show_privacy: bool,
    pub show_grant: bool,
    pub show_third_party: bool,
    pub settings_about: bool,
    pub lib_filter: u8,
    pub save_progress: String,
    pub last_status: Option<Status>,
    pub hotkey: Option<HotkeyHandle>,
    pub hotkey_rx: Option<Receiver<()>>,
    validation_rx: Option<Receiver<ValidationEvent>>,
    export_rx: Option<Receiver<ExportEvent>>,
    close_requested: bool,
    _lock: LockGuard,
}

enum PollAction {
    Recording(Status),
    ClientExited,
    ServerExited(Option<PathBuf>, SessionRecord),
    Failed(String, SessionRecord),
    StopProgress(String),
    StopReady(StopOutcome, SessionRecord),
    StopFailed(String, SessionRecord),
}

impl App {
    pub fn new(
        bundle_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        skip_verify: bool,
    ) -> Result<Self> {
        let data = DataPaths::resolve(data_dir.clone())?;
        let lock = LockGuard::acquire(&data)?;
        let core = Core::load(bundle_dir, data_dir, skip_verify)?;
        let screen = if !core.profile.accepted_consent() {
            Screen::Welcome
        } else if core.profile.display_name.trim().is_empty() {
            Screen::Name
        } else {
            Screen::Home
        };
        let export_dir = export::default_export_dir(&core.config);
        let notice = if core.recovered_count > 0 {
            Some(format!(
                "Recovered {} previous session{}. It is in your session list.",
                core.recovered_count,
                if core.recovered_count == 1 { "" } else { "s" }
            ))
        } else {
            None
        };
        let name_input = core.profile.display_name.clone();
        Ok(Self {
            core,
            screen,
            phase: Phase::Idle,
            runner: None,
            error: None,
            notice,
            name_input,
            consent_checked: false,
            export_consent: false,
            export_dir_input: export_dir.to_string_lossy().to_string(),
            export_session: None,
            export_state: None,
            result_session: None,
            selected_session: None,
            confirm_new_world: false,
            confirm_delete: None,
            stop_confirm: false,
            show_privacy: false,
            show_grant: false,
            show_third_party: false,
            settings_about: false,
            lib_filter: 0,
            save_progress: String::new(),
            last_status: None,
            hotkey: None,
            hotkey_rx: None,
            validation_rx: None,
            export_rx: None,
            close_requested: false,
            _lock: lock,
        })
    }

    pub fn accept_consent(&mut self) {
        let mut updated = self.core.profile.clone();
        updated.consent_version = CONSENT_VERSION.into();
        updated.consent_accepted_at = now_secs();
        if let Err(e) = updated.save(&self.core.data.root) {
            self.error = Some(format!("Couldn't save your choice: {e:#}"));
            return;
        }
        self.core.profile = updated;
        self.consent_checked = false;
        self.screen = if self.core.profile.display_name.trim().is_empty() {
            Screen::Name
        } else {
            Screen::Home
        };
    }

    pub fn save_name(&mut self) {
        let name = self.name_input.trim().to_string();
        if name.is_empty() {
            if matches!(self.screen, Screen::Welcome | Screen::Name) {
                self.error = Some("Enter a name or nickname.".into());
            }
            return;
        }
        if name.chars().count() > 24 {
            self.error = Some("Keep your display name to 24 characters or fewer.".into());
            return;
        }
        let mut updated = self.core.profile.clone();
        updated.display_name = name;
        if updated.consent_version.is_empty() {
            updated.consent_version = CONSENT_VERSION.into();
            updated.consent_accepted_at = now_secs();
        }
        if let Err(e) = updated.save(&self.core.data.root) {
            self.error = Some(format!("Couldn't save your name: {e:#}"));
            return;
        }
        self.core.profile = updated;
        self.name_input = self.core.profile.display_name.clone();
        self.error = None;
        if matches!(self.screen, Screen::Welcome | Screen::Name) {
            self.screen = Screen::Home;
        }
    }

    /// Welcome screen combined form: validate the name, record consent, and
    /// enter Home.
    pub fn finish_setup(&mut self) {
        let name = self.name_input.trim().to_string();
        if name.is_empty() || name.chars().count() > 24 {
            self.error = Some("Enter a name or nickname (up to 24 characters).".into());
            return;
        }
        if !self.consent_checked {
            self.error = Some("Please read and agree to the plain-language agreement.".into());
            return;
        }
        let mut updated = self.core.profile.clone();
        updated.display_name = name;
        updated.consent_version = CONSENT_VERSION.into();
        updated.consent_accepted_at = now_secs();
        if let Err(e) = updated.save(&self.core.data.root) {
            self.error = Some(format!("Couldn't save your setup: {e:#}"));
            return;
        }
        self.core.profile = updated;
        self.name_input = self.core.profile.display_name.clone();
        self.consent_checked = false;
        self.error = None;
        self.screen = Screen::Home;
    }

    pub fn open_result(&mut self, session_id: &str) {
        if self.core.session(session_id).is_some() {
            self.result_session = Some(session_id.to_string());
            self.selected_session = Some(session_id.to_string());
            self.error = None;
            self.screen = Screen::Result;
        }
    }

    pub fn open_export(&mut self, session_id: &str) {
        if self.core.session(session_id).is_none() {
            self.error = Some("That session is not in the library.".into());
            return;
        }
        self.export_session = Some(session_id.to_string());
        self.export_state = None;
        self.export_consent = false;
        self.error = None;
        self.screen = Screen::Export;
    }

    pub fn retry_export(&mut self) {
        if let Some(id) = self.export_state.as_ref().map(|e| e.session_id.clone()) {
            self.start_export(&id);
        }
    }

    pub fn go_home(&mut self) {
        if !matches!(
            self.phase,
            Phase::Starting | Phase::Recording | Phase::Saving | Phase::Validating
        ) {
            self.screen = Screen::Home;
            self.error = None;
        }
    }

    pub fn go_library(&mut self) {
        if !matches!(
            self.phase,
            Phase::Starting | Phase::Recording | Phase::Saving | Phase::Validating
        ) {
            self.screen = Screen::Library;
            self.error = None;
        }
    }

    pub fn go_settings(&mut self) {
        if !matches!(
            self.phase,
            Phase::Starting | Phase::Recording | Phase::Saving | Phase::Validating
        ) {
            self.settings_about = false;
            self.screen = Screen::Settings;
            self.error = None;
        }
    }

    pub fn start_playing(&mut self) {
        if self.runner.is_some() {
            return;
        }
        self.error = None;
        self.notice = None;
        match self.core.start_session() {
            Ok(runner) => {
                self.runner = Some(runner);
                self.phase = Phase::Starting;
                self.last_status = None;
                self.screen = Screen::Running;
                self.save_progress.clear();
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                self.phase = Phase::Error;
                self.screen = Screen::Home;
            }
        }
    }

    pub fn start_new_world(&mut self) {
        match self.core.create_world() {
            Ok(_) => {
                self.confirm_new_world = false;
                self.start_playing();
            }
            Err(e) => {
                self.confirm_new_world = false;
                self.error = Some(format!("{e:#}"));
            }
        }
    }

    pub fn begin_stop(&mut self) {
        if !matches!(self.phase, Phase::Starting | Phase::Recording) {
            return;
        }
        if let Some(runner) = self.runner.as_mut() {
            match runner.begin_stop() {
                Ok(()) => {
                    self.phase = Phase::Saving;
                    self.save_progress = "Saving the take".into();
                    self.stop_hotkey();
                }
                Err(e) => {
                    // Keep the runner alive and polled so the user can retry
                    // or close the game instead of leaving a hidden process.
                    self.error = Some(format!("Could not ask the game to save: {e:#}"));
                }
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_hotkey();
        self.poll_validation();
        self.poll_export();

        let mut action = None;
        if let Some(mut runner) = self.runner.take() {
            match self.phase {
                Phase::Starting | Phase::Recording => match runner.poll() {
                    RunEvent::Recording(status) => action = Some(PollAction::Recording(status)),
                    RunEvent::ClientExited => action = Some(PollAction::ClientExited),
                    RunEvent::ServerExited => action = Some(PollAction::ServerExited(
                        runner.take_dir_hint().map(|p| p.to_path_buf()),
                        runner.session.clone(),
                    )),
                    RunEvent::Failed(e) => {
                        action = Some(PollAction::Failed(e, runner.session.clone()))
                    }
                    RunEvent::Tick => {}
                },
                Phase::Saving => match runner.poll_stop() {
                    StopEvent::InProgress(msg) => action = Some(PollAction::StopProgress(msg)),
                    StopEvent::Ready(outcome) => {
                        action = Some(PollAction::StopReady(outcome, runner.session.clone()))
                    }
                    StopEvent::Failed(e) => {
                        action = Some(PollAction::StopFailed(e, runner.session.clone()))
                    }
                },
                _ => {}
            }
            self.runner = Some(runner);
        }

        match action {
            Some(PollAction::Recording(status)) => {
                self.phase = Phase::Recording;
                self.last_status = Some(status);
                self.start_hotkey();
            }
            Some(PollAction::ClientExited) => {
                if matches!(self.phase, Phase::Recording | Phase::Starting) {
                    self.notice = Some("The game closed. Saving the session.".into());
                    self.begin_stop();
                }
            }
            Some(PollAction::ServerExited(take, session)) => {
                self.runner = None;
                let take = take.or_else(|| {
                    session
                        .take_dir
                        .as_ref()
                        .and_then(|d| self.core.world.as_ref().map(|w| w.dir.join(d)))
                });
                self.start_validation_with(
                    session,
                    take,
                    Some("The game server stopped unexpectedly.".into()),
                );
            }
            Some(PollAction::Failed(msg, session)) => {
                if let Some(r) = self.runner.as_mut() {
                    r.abort();
                }
                self.runner = None;
                self.fail_session(msg, session);
            }
            Some(PollAction::StopProgress(msg)) => {
                self.save_progress = msg;
            }
            Some(PollAction::StopReady(outcome, session)) => {
                self.runner = None;
                self.start_validation_with(session, outcome.take_dir, outcome.error);
            }
            Some(PollAction::StopFailed(msg, session)) => {
                self.runner = None;
                self.fail_session(msg, session);
            }
            None => {}
        }

        // Close handling: a recording is saved before the window disappears.
        let close = ctx.input(|i| i.viewport().close_requested());
        if close && !self.close_requested {
            if matches!(
                self.phase,
                Phase::Starting | Phase::Recording | Phase::Saving | Phase::Validating
            ) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_requested = true;
                self.notice = Some("Saving before closing.".into());
                if matches!(self.phase, Phase::Starting | Phase::Recording) {
                    self.begin_stop();
                }
            } else if self
                .export_state
                .as_ref()
                .map(|e| e.result.is_none() && e.error.is_none())
                .unwrap_or(false)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_requested = true;
                self.notice = Some("Finishing the export before closing.".into());
            }
        }
        let busy = matches!(
            self.phase,
            Phase::Starting | Phase::Recording | Phase::Saving | Phase::Validating
        );
        let exporting = self
            .export_state
            .as_ref()
            .map(|e| e.result.is_none() && e.error.is_none())
            .unwrap_or(false);
        if self.close_requested && !busy && !exporting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if busy || exporting {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn fail_session(&mut self, msg: String, mut session: SessionRecord) {
        session.state = "failed".into();
        session.error = Some(msg.clone());
        session.ended_at = now_secs();
        let _ = self.core.store_session(&session);
        self.result_session = Some(session.session_id.clone());
        self.phase = Phase::Error;
        self.screen = Screen::Result;
        self.error = Some(msg);
        self.stop_hotkey();
    }

    fn start_validation_with(
        &mut self,
        mut session: SessionRecord,
        take: Option<PathBuf>,
        stop_error: Option<String>,
    ) {
        let Some(take) = take else {
            self.fail_session(
                "No take was written. The world is safe; check the logs and try again.".into(),
                session,
            );
            return;
        };
        if !take.is_dir() {
            self.fail_session(
                format!("The take folder is missing: {}", take.display()),
                session,
            );
            return;
        }
        if let Some(world) = self.core.world_for(&session.world_id) {
            if let Ok(rel) = world.relative_take_dir(&take) {
                session.take_dir = Some(rel);
            }
        }
        session.state = "saving".into();
        let _ = self.core.store_session(&session);
        self.phase = Phase::Validating;
        self.save_progress = "Checking the recording".into();
        self.stop_hotkey();

        let bundle = self.core.bundle.clone();
        let session_thread = session.clone();
        let take_thread = take.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let repair = if session::needs_repair(&take_thread) {
                session::repair_take(&take_thread)
            } else {
                Ok(())
            };
            let report = repair.and_then(|_| validate::run_check(&bundle, &take_thread));
            let mut quality = session_thread.quality.clone();
            let mut recovered = session_thread.recovered;
            if let Ok(rep) = &report {
                if rep.usable() && quality != "bad" && quality != "good" {
                    let _ = session::tag_take(&take_thread, "good", "collector");
                }
                let meta = session::read_meta_value(&take_thread);
                if let Some(q) = meta.get("quality").and_then(|v| v.as_str()) {
                    quality = q.to_string();
                }
                recovered = meta
                    .get("recovered")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(recovered);
            }
            let _ = tx.send(ValidationEvent {
                session: session_thread,
                report: report.map_err(|e| format!("{e:#}")),
                quality,
                recovered,
                stop_error,
            });
        });
        self.validation_rx = Some(rx);
    }

    fn poll_validation(&mut self) {
        let Some(rx) = self.validation_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(ev) => {
                self.apply_validation(ev);
            }
            Err(TryRecvError::Disconnected) => {
                self.phase = Phase::Error;
                self.error = Some("The validation worker stopped unexpectedly.".into());
            }
            Err(TryRecvError::Empty) => {
                self.validation_rx = Some(rx);
            }
        }
    }

    fn apply_validation(&mut self, ev: ValidationEvent) {
        let ValidationEvent {
            mut session,
            report,
            quality,
            recovered,
            stop_error,
        } = ev;
        session.quality = quality.clone();
        session.recovered = recovered;
        match report {
            Ok(report) => {
                let mut summary = report.summary();
                // The worker tags an untagged usable take as "good" after the
                // validator runs. Keep the local summary in step with the meta
                // the export will read back.
                summary.quality = quality;
                session.ticks = summary.ticks;
                session.duration_s = summary.duration_s;
                session.validation = Some(summary.clone());
                session.state = if summary.passed { "saved".into() } else { "review".into() };
                session.ended_at = now_secs();
                session.error = None;
                if !summary.passed {
                    self.error = Some(
                        "The recording was saved, but it did not pass the structural check."
                            .into(),
                    );
                } else if stop_error.is_some() {
                    self.notice = stop_error.clone();
                }
            }
            Err(e) => {
                session.state = "review".into();
                session.ended_at = now_secs();
                session.error = Some(e.clone());
                self.error = Some(format!("The take was saved, but validation failed: {e}"));
            }
        }
        let _ = self.core.store_session(&session);
        self.result_session = Some(session.session_id.clone());
        self.selected_session = Some(session.session_id.clone());
        self.screen = Screen::Result;
        self.phase = Phase::Done;
        self.save_progress.clear();
        self.last_status = None;
        self.runner = None;
    }

    fn start_hotkey(&mut self) {
        if self.hotkey.is_some() {
            return;
        }
        if let Some((handle, rx)) = process::start_hotkey() {
            self.hotkey = Some(handle);
            self.hotkey_rx = Some(rx);
        }
    }

    fn stop_hotkey(&mut self) {
        if let Some(mut h) = self.hotkey.take() {
            h.stop();
        }
        self.hotkey_rx = None;
    }

    fn poll_hotkey(&mut self) {
        let Some(rx) = &self.hotkey_rx else {
            return;
        };
        if rx.try_recv().is_ok() && self.phase == Phase::Recording {
            self.notice = Some("F8 pressed. Saving the session.".into());
            self.begin_stop();
        }
    }

    pub fn start_export(&mut self, session_id: &str) {
        let Some(session) = self.core.session(session_id).cloned() else {
            self.error = Some("That session is not in the library.".into());
            return;
        };
        let Some(summary) = session.validation.clone() else {
            self.error = Some("That session has not been validated yet.".into());
            return;
        };
        if !summary.passed || summary.errors != 0 || summary.rows == 0 || summary.ticks == 0 {
            self.error = Some(
                "This session did not pass the check, so it can't be exported.".into(),
            );
            return;
        }
        let Some(world) = self.core.world_for(&session.world_id) else {
            self.error = Some("The world for that session is missing.".into());
            return;
        };
        let Some(take) = session.take_path(&world.dir) else {
            self.error = Some("The take folder for that session is missing.".into());
            return;
        };
        if !take.is_dir() {
            self.error = Some("The take folder is missing from this PC.".into());
            return;
        }
        let dest = PathBuf::from(self.export_dir_input.trim());
        if dest.as_os_str().is_empty() {
            self.error = Some("Choose a folder for the bundle.".into());
            return;
        }
        if self.export_state.is_some() && self.export_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let bundle = self.core.bundle.clone();
        let data = self.core.data.clone();
        let profile = self.core.profile.clone();
        let session_thread = session.clone();
        let take_thread = take.clone();
        let opts = ExportOptions {
            destination_dir: dest,
            consent_accepted_at: now_secs(),
        };
        self.export_state = Some(ExportUi {
            session_id: session_id.to_string(),
            stage: "Preparing the bundle".into(),
            done: 0,
            total: 0,
            result: None,
            error: None,
        });
        self.export_rx = Some(rx);
        self.export_session = Some(session_id.to_string());
        self.screen = Screen::Export;
        self.error = None;
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = export::export_bundle(
                &bundle,
                &data,
                &world,
                &profile,
                &session_thread,
                &take_thread,
                &summary,
                &opts,
                |stage, done, total| {
                    let _ = progress_tx.send(ExportEvent::Progress {
                        stage: stage.to_string(),
                        done,
                        total,
                    });
                },
            );
            let _ = tx.send(ExportEvent::Done(result.map_err(|e| format!("{e:#}"))));
        });
    }

    fn poll_export(&mut self) {
        let Some(rx) = self.export_rx.take() else {
            return;
        };
        // Keep the receiver while the worker may still send progress, and drop
        // it once the final message arrived or the sender went away.
        let mut keep = true;
        loop {
            match rx.try_recv() {
                Ok(ExportEvent::Progress { stage, done, total }) => {
                    if let Some(state) = self.export_state.as_mut() {
                        state.stage = stage;
                        state.done = done;
                        state.total = total;
                    }
                }
                Ok(ExportEvent::Done(result)) => {
                    keep = false;
                    match result {
                        Ok(res) => {
                            let id = self
                                .export_state
                                .as_ref()
                                .map(|e| e.session_id.clone());
                            if let Some(id) = id {
                                if let Some(mut session) = self.core.session(&id).cloned() {
                                    // The export worker re-validates the take;
                                    // keep the library record aligned with the
                                    // fresh summary that went into the bundle.
                                    session.validation = Some(res.validation.clone());
                                    if !res.validation.quality.is_empty() {
                                        session.quality = res.validation.quality.clone();
                                    }
                                    if res.validation.passed {
                                        session.state = "saved".into();
                                        session.error = None;
                                    }
                                    session.ticks = res.validation.ticks;
                                    session.duration_s = res.validation.duration_s;
                                    let _ = export::write_export_record(
                                        &mut session,
                                        &res,
                                        &self.core.data,
                                    );
                                    let _ = self.core.store_session(&session);
                                }
                            }
                            if let Some(parent) = res.path.parent() {
                                self.core.config.last_export_dir =
                                    Some(parent.to_string_lossy().to_string());
                                let _ = self.core.config.save(&self.core.data.root);
                            }
                            if let Some(state) = self.export_state.as_mut() {
                                state.result = Some(res);
                                state.stage = "Bundle ready".into();
                            }
                        }
                        Err(e) => {
                            if let Some(state) = self.export_state.as_mut() {
                                state.error = Some(e);
                                state.stage = "Export failed".into();
                            }
                        }
                    }
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    keep = false;
                    if let Some(state) = self.export_state.as_mut() {
                        state.error = Some("The export worker stopped unexpectedly.".into());
                    }
                    break;
                }
            }
        }
        if keep {
            self.export_rx = Some(rx);
        }
    }

    pub fn delete_session(&mut self, id: &str) {
        let Some(session) = self.core.session(id).cloned() else {
            return;
        };
        if matches!(session.state.as_str(), "starting" | "recording" | "stopping" | "saving") {
            self.error = Some("This session is still running.".into());
            return;
        }
        let exporting = self
            .export_state
            .as_ref()
            .map(|e| e.session_id == id && e.result.is_none() && e.error.is_none())
            .unwrap_or(false);
        if exporting {
            self.error = Some("Wait for the export to finish before deleting this session.".into());
            return;
        }
        if let Some(world) = self.core.world_for(&session.world_id) {
            if let Some(take) = session.take_path(&world.dir) {
                if take.exists() {
                    if let Err(e) = fs::remove_dir_all(&take) {
                        self.error = Some(format!(
                            "Couldn't delete the recording files: {e}. Nothing was removed from your library."
                        ));
                        return;
                    }
                }
            }
        }
        let session_file = self
            .core
            .data
            .sessions
            .join(format!("{}.json", session.session_id));
        match fs::remove_file(&session_file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                self.error = Some(format!(
                    "Couldn't delete the session record: {e}. Try again."
                ));
                return;
            }
        }
        self.core.sessions.retain(|s| s.session_id != id);
        if self.selected_session.as_deref() == Some(id) {
            self.selected_session = None;
        }
        if self.result_session.as_deref() == Some(id) {
            self.result_session = None;
            self.screen = Screen::Home;
        }
        self.confirm_delete = None;
    }

    pub fn current_result(&self) -> Option<&SessionRecord> {
        self.result_session
            .as_ref()
            .and_then(|id| self.core.session(id))
    }

    pub fn open_data_folder(&self) {
        crate::paths::open_in_explorer(&self.core.data.root);
    }

    pub fn privacy_text(&self) -> &'static str {
        PRIVACY
    }

    pub fn privacy_hash(&self) -> String {
        privacy_sha256()
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        crate::ui::draw(self, ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_hotkey();
        if let Some(r) = self.runner.as_mut() {
            r.abort();
        }
        self.runner = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    fn write_min_bundle(root: &Path) {
        fs::create_dir_all(root.join("luanti").join("bin")).unwrap();
        fs::write(root.join("luanti").join("bin").join("luanti.exe"), b"luanti").unwrap();
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::write(root.join("tools").join("ferncove.exe"), b"validator").unwrap();
        for m in ferncove_recorder_bundled_mods() {
            let dir = root.join("luanti").join("mods").join(m);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("mod.lua"), b"-- mod").unwrap();
        }
        fs::write(root.join("luanti").join("mods").join("mods_here.txt"), b"mods").unwrap();
        let version = serde_json::json!({
            "format": 1,
            "release": crate::APP_VERSION,
            "luanti": crate::LUANTI_VERSION,
            "mineclonia": crate::MINECLONIA_VERSION,
            "collector_protocol": crate::COLLECTOR_PROTOCOL,
            "recorder_schema": crate::RECORDER_SCHEMA,
            "bundle_format": crate::BUNDLE_FORMAT
        });
        fs::write(
            root.join("VERSION.json"),
            serde_json::to_vec_pretty(&version).unwrap(),
        )
        .unwrap();
    }

    fn ferncove_recorder_bundled_mods() -> [&'static str; 4] {
        crate::BUNDLED_MODS
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ferncove-app-{tag}-{}",
            crate::model::new_uuid()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn core_load_without_orphans_does_not_sleep() {
        let dir = temp_dir("load");
        let bundle = dir.join("bundle");
        write_min_bundle(&bundle);
        let data = dir.join("data");
        let t0 = Instant::now();
        let core = Core::load(Some(bundle), Some(data), true).unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(core.recovered_count, 0);
        assert!(
            elapsed < Duration::from_millis(350),
            "Core::load took {:?}",
            elapsed
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_session_keeps_newest_first_without_resorting() {
        let dir = temp_dir("order");
        let bundle = dir.join("bundle");
        write_min_bundle(&bundle);
        let data = dir.join("data");
        let mut core = Core::load(Some(bundle), Some(data), true).unwrap();
        let mut older = SessionRecord {
            session_id: crate::model::new_id("ses"),
            take_uid: crate::model::new_id("take"),
            started_at: 100,
            ..SessionRecord::default()
        };
        let newer = SessionRecord {
            session_id: crate::model::new_id("ses"),
            take_uid: crate::model::new_id("take"),
            started_at: 300,
            ..SessionRecord::default()
        };
        let middle = SessionRecord {
            session_id: crate::model::new_id("ses"),
            take_uid: crate::model::new_id("take"),
            started_at: 200,
            ..SessionRecord::default()
        };
        core.store_session(&older).unwrap();
        core.store_session(&newer).unwrap();
        core.store_session(&middle).unwrap();
        let order: Vec<u64> = core.sessions.iter().map(|s| s.started_at).collect();
        assert_eq!(order, vec![300, 200, 100]);
        older.state = "review".into();
        core.store_session(&older).unwrap();
        let order: Vec<u64> = core.sessions.iter().map(|s| s.started_at).collect();
        assert_eq!(order, vec![300, 200, 100]);
        assert_eq!(core.sessions[2].state, "review");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_guard_recovers_stale_lock_and_cleans_up() {
        let dir = temp_dir("lock");
        let data = DataPaths::resolve(Some(dir.join("data"))).unwrap();
        fs::write(data.lock(), b"not-a-pid").unwrap();
        {
            let _guard = LockGuard::acquire(&data).unwrap();
            assert!(data.lock().is_file());
            assert_eq!(
                fs::read_to_string(data.lock()).unwrap(),
                std::process::id().to_string()
            );
        }
        assert!(!data.lock().exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
