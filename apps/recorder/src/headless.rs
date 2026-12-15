//! Headless end-to-end smoke path used for CI-style verification of the whole
//! collector flow without opening a window.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::app::Core;
use crate::bundle::CONSENT_VERSION;
use crate::export::{self, ExportOptions};
use crate::model::{now_secs, Profile};
use crate::runner::{RunEvent, StopEvent};
use crate::session;
use crate::validate;

#[derive(Clone, Debug)]
pub struct SmokeOptions {
    pub bundle: Option<PathBuf>,
    pub data: PathBuf,
    pub seconds: f64,
    pub skip_verify: bool,
    pub export_dir: Option<PathBuf>,
}

pub fn smoke(opts: SmokeOptions) -> Result<Value> {
    let mut core = Core::load(opts.bundle.clone(), Some(opts.data.clone()), opts.skip_verify)
        .context("load collector state")?;
    prepare_profile(&mut core.profile, &core.data.root)?;

    let mut runner = core.start_session().context("start session")?;
    let session_id = runner.session.session_id.clone();
    let take_uid = runner.session.take_uid.clone();

    // 1. Wait until the recorder reports a live recording, or fail early if a
    //    process dies before that.
    let start_deadline = Instant::now() + Duration::from_secs(240);
    let mut recording = false;
    let mut client_gone = false;
    while !recording {
        if Instant::now() > start_deadline {
            let tail = crate::process::tail(&runner.client_log, 3000);
            let stail = crate::process::tail(&runner.server_log, 3000);
            runner.abort();
            anyhow::bail!(
                "timed out waiting for recording\nclient log:\n{tail}\nserver log:\n{stail}"
            );
        }
        match runner.poll() {
            RunEvent::Recording(_) => recording = true,
            RunEvent::ClientExited => {
                if runner.status().map(|s| s.recording()).unwrap_or(false) {
                    recording = true;
                    client_gone = true;
                } else {
                    runner.begin_stop()?;
                    let _ = drive_stop(&mut runner)?;
                    anyhow::bail!("the game closed before recording started");
                }
            }
            RunEvent::ServerExited => {
                let tail = crate::process::tail(&runner.server_log, 3000);
                runner.abort();
                anyhow::bail!("server exited before recording started:\n{tail}");
            }
            RunEvent::Failed(e) => {
                runner.abort();
                anyhow::bail!("runner failed: {e}");
            }
            RunEvent::Tick => std::thread::sleep(Duration::from_millis(100)),
        }
    }

    // 2. Record for the requested wall-clock duration while still watching the
    //    child processes, then ask the game to stop and save.
    let record_until = Instant::now() + Duration::from_secs_f64(opts.seconds.max(0.5));
    let mut client_closed_early = client_gone;
    while !client_closed_early && Instant::now() < record_until {
        match runner.poll() {
            RunEvent::ClientExited => {
                client_closed_early = true;
            }
            RunEvent::ServerExited => {
                let tail = crate::process::tail(&runner.server_log, 3000);
                runner.abort();
                anyhow::bail!("server exited during recording:\n{tail}");
            }
            RunEvent::Failed(e) => {
                runner.abort();
                anyhow::bail!("runner failed during recording: {e}");
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    runner.begin_stop().context("begin stop")?;
    let outcome = drive_stop(&mut runner)?;
    let stop_error = outcome.error.clone();
    let take_dir = outcome
        .take_dir
        .context("no take directory was written by the session")?;
    drop(runner);

    // 3. Repair (if a crash left a torn shard) and validate.
    if session::needs_repair(&take_dir) {
        session::repair_take(&take_dir).context("repair take")?;
    }
    let report = validate::run_check(&core.bundle, &take_dir).context("validate take")?;
    let mut summary = report.summary();
    if report.usable() {
        let meta = session::read_meta_value(&take_dir);
        let quality = meta.get("quality").and_then(|v| v.as_str()).unwrap_or("");
        if quality != "bad" && quality != "good" {
            session::tag_take(&take_dir, "good", "collector")?;
        }
    }
    let meta = session::read_meta_value(&take_dir);
    let quality = meta
        .get("quality")
        .and_then(|v| v.as_str())
        .unwrap_or("untagged")
        .to_string();
    summary.quality = quality.clone();

    let mut session = core
        .session(&session_id)
        .cloned()
        .unwrap_or_else(|| crate::model::SessionRecord {
            session_id: session_id.clone(),
            take_uid: take_uid.clone(),
            ..Default::default()
        });
    let world = core
        .world_for(&session.world_id)
        .context("world for session is missing")?;
    let rel = world.relative_take_dir(&take_dir)?;
    session.take_dir = Some(rel);
    session.quality = quality.clone();
    session.ticks = summary.ticks;
    session.duration_s = summary.duration_s;
    session.validation = Some(summary.clone());
    session.state = if summary.passed { "saved".into() } else { "review".into() };
    session.ended_at = now_secs();
    session.error = stop_error.clone();
    session.server_pid = None;
    session.client_pid = None;
    core.store_session(&session)?;

    // 4. Export a sanitized bundle. A failed take is never exported.
    let mut bundle_json = Value::Null;
    if summary.passed && summary.errors == 0 {
        let export_dir = opts
            .export_dir
            .clone()
            .unwrap_or_else(|| core.data.exports.join("smoke"));
        let result = export::export_bundle(
            &core.bundle,
            &core.data,
            &world,
            &core.profile,
            &session,
            &take_dir,
            &summary,
            &ExportOptions {
                destination_dir: export_dir,
                consent_accepted_at: now_secs(),
            },
            |_, _, _| {},
        )
        .context("export bundle")?;
        export::write_export_record(&mut session, &result, &core.data)?;
        bundle_json = json!({
            "path": result.path.to_string_lossy(),
            "bytes": result.bytes,
            "sha256": result.sha256,
            "bundle_id": result.bundle_id,
        });
    }

    Ok(json!({
        "ok": summary.passed && summary.errors == 0,
        "session_id": session_id,
        "take_uid": take_uid,
        "take_dir": take_dir.to_string_lossy(),
        "quality": quality,
        "client_closed_early": client_closed_early,
        "stop_error": stop_error,
        "validation": summary,
        "validation_errors": report.errors,
        "validation_warnings": report.warnings,
        "bundle": bundle_json,
        "data_root": core.data.root.to_string_lossy(),
        "version": core.version.release,
    }))
}

fn drive_stop(runner: &mut crate::runner::Runner) -> Result<crate::runner::StopOutcome> {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if Instant::now() > deadline {
            runner.abort();
            anyhow::bail!("timed out waiting for the session to save");
        }
        match runner.poll_stop() {
            StopEvent::InProgress(_) => std::thread::sleep(Duration::from_millis(150)),
            StopEvent::Ready(outcome) => return Ok(outcome),
            StopEvent::Failed(e) => anyhow::bail!("stop failed: {e}"),
        }
    }
}

fn prepare_profile(profile: &mut Profile, data_root: &Path) -> Result<()> {
    let mut changed = false;
    if profile.display_name.trim().is_empty() {
        profile.display_name = "Smoke Test".into();
        changed = true;
    }
    if !profile.accepted_consent() {
        profile.consent_version = CONSENT_VERSION.into();
        profile.consent_accepted_at = now_secs();
        changed = true;
    }
    if changed {
        profile.save(data_root)?;
    }
    Ok(())
}
