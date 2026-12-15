//! Persisted relay state: only SHA-256 hashes, role/stream/expiry/used
//! metadata, current session/high-water, retired-session tombstones and ring
//! metadata. Observation bodies never reach this file.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const STATE_FILE_NAME: &str = "state.json";
pub const STATE_LOCK_NAME: &str = ".state.lock";
pub const STATE_VERSION: u32 = 1;
pub const MAX_RETIRED_SESSIONS: usize = 1024;
pub const MAX_RING_BATCHES: u32 = 8;
pub const MAX_RING_BYTES: u64 = 1024 * 1024;
const LOCK_STALE_AFTER: Duration = Duration::from_secs(10);
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedState {
    pub v: u32,
    #[serde(default)]
    pub streams: BTreeMap<String, StreamRecord>,
}

impl PersistedState {
    pub fn new() -> Self {
        Self {
            v: STATE_VERSION,
            streams: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StreamRecord {
    pub label: String,
    pub player: String,
    pub created_at: u64,
    pub revoked: bool,
    pub publish_sha256: String,
    pub join_sha256: String,
    pub join_expires_at: u64,
    pub join_used: bool,
    #[serde(default)]
    pub subscribe_sha256: Option<String>,
    #[serde(default)]
    pub client_nonce_sha256: Option<String>,
    #[serde(default)]
    pub current_session: Option<SessionRecord>,
    #[serde(default)]
    pub retired_sessions: BTreeMap<String, RetiredSession>,
    #[serde(default)]
    pub ring: RingMeta,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub high_water: u64,
    #[serde(default)]
    pub started_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetiredSession {
    pub retired_at: u64,
    pub last_seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RingMeta {
    pub max_batches: u32,
    pub max_bytes: u64,
    pub batches: u32,
    pub bytes: u64,
    pub accepted_batches: u64,
    pub dropped_batches: u64,
}

impl Default for RingMeta {
    fn default() -> Self {
        Self {
            max_batches: MAX_RING_BATCHES,
            max_bytes: MAX_RING_BYTES,
            batches: 0,
            bytes: 0,
            accepted_batches: 0,
            dropped_batches: 0,
        }
    }
}

pub fn state_path(state_dir: &Path) -> std::path::PathBuf {
    state_dir.join(STATE_FILE_NAME)
}

pub fn parse_state_bytes(bytes: &[u8]) -> Result<PersistedState> {
    let mut st: PersistedState = serde_json::from_slice(bytes).context("parse relay state")?;
    if st.v != STATE_VERSION {
        bail!("unsupported relay state version {}", st.v);
    }
    // The observation ring is memory-only; normalize its live counters on
    // load while keeping cumulative metadata.
    for rec in st.streams.values_mut() {
        rec.ring.max_batches = MAX_RING_BATCHES;
        rec.ring.max_bytes = MAX_RING_BYTES;
        rec.ring.batches = 0;
        rec.ring.bytes = 0;
    }
    Ok(st)
}

pub fn load_state(state_dir: &Path) -> Result<PersistedState> {
    let path = state_path(state_dir);
    match fs::read(&path) {
        Ok(bytes) => parse_state_bytes(&bytes).with_context(|| format!("parse {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PersistedState::new()),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

pub fn save_state(state_dir: &Path, st: &PersistedState) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(st).context("serialize relay state")?;
    atomic_write(&state_path(state_dir), &bytes)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically replace `path` with `bytes` via a same-directory temp file and
/// rename, with short retries for Windows sharing violations.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
    }
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("state.json");
    let tmp = path.with_file_name(format!(".{name}.tmp.{}.{}", std::process::id(), n));
    let result = (|| -> Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("create temp {}", tmp.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("write temp {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("sync temp {}", tmp.display()))?;
        drop(f);
        let mut last_err = None;
        for attempt in 0..8u32 {
            match fs::rename(&tmp, path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(Duration::from_millis(2u64 << attempt.min(5)));
                }
            }
        }
        Err(last_err.unwrap()).with_context(|| format!("rename {} -> {}", tmp.display(), path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn is_lock_contention(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::AlreadyExists
        || e.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33))
}

pub fn state_lock_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_LOCK_NAME)
}

/// Cross-process lock held while a process reads, mutates and atomically
/// rewrites `state.json`.  This closes the read-modify-write race between a
/// running `serve` process and out-of-process `stream create/revoke` admin
/// commands (for example, a revoke can no longer be silently overwritten by a
/// batch that was validated concurrently).  The lock file is removed on drop;
/// stale locks left by a crashed process are reclaimed after a short timeout.
pub struct StateLock {
    path: PathBuf,
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn acquire_state_lock(state_dir: &Path) -> Result<StateLock> {
    fs::create_dir_all(state_dir)
        .with_context(|| format!("create state dir {}", state_dir.display()))?;
    let path = state_lock_path(state_dir);
    let deadline = Instant::now() + LOCK_WAIT_TIMEOUT;
    let mut backoff_ms = 1u64;
    loop {
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                let _ = write!(f, "{}", std::process::id());
                return Ok(StateLock { path });
            }
            Err(e) if is_lock_contention(&e) => {
                // On Windows a lock file removed by its previous owner can
                // briefly be in delete-pending state; CreateFile then fails
                // with access denied/sharing violation rather than
                // AlreadyExists.  Treat that as contention and retry.
                let stale = fs::metadata(&path)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.elapsed().ok())
                    .map(|age| age > LOCK_STALE_AFTER)
                    .unwrap_or(false);
                if stale {
                    let _ = fs::remove_file(&path);
                    continue;
                }
                if Instant::now() >= deadline {
                    bail!("timed out waiting for relay state lock {}", path.display());
                }
                std::thread::sleep(Duration::from_millis(backoff_ms));
                backoff_ms = (backoff_ms * 2).min(10);
            }
            Err(e) => {
                return Err(e).with_context(|| format!("create state lock {}", path.display()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ferncove_relay_store_{}_{}_{}",
            name,
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn state_round_trips_and_replaces_atomically() {
        let dir = temp_dir("roundtrip");
        let mut st = PersistedState::new();
        st.streams.insert(
            "st_test".into(),
            StreamRecord {
                label: "lab".into(),
                player: "bot".into(),
                created_at: 1,
                revoked: false,
                publish_sha256: "a".repeat(64),
                join_sha256: "b".repeat(64),
                join_expires_at: 999,
                join_used: false,
                subscribe_sha256: None,
                client_nonce_sha256: None,
                current_session: Some(SessionRecord {
                    session_id: "s1".into(),
                    high_water: 12,
                    started_at: 1,
                }),
                retired_sessions: BTreeMap::new(),
                ring: RingMeta::default(),
            },
        );
        save_state(&dir, &st).unwrap();
        let loaded = load_state(&dir).unwrap();
        assert_eq!(loaded.streams["st_test"].publish_sha256, "a".repeat(64));
        assert_eq!(loaded.streams["st_test"].current_session.as_ref().unwrap().high_water, 12);
        // Second save replaces the file cleanly.
        st.streams.get_mut("st_test").unwrap().ring.accepted_batches = 3;
        save_state(&dir, &st).unwrap();
        let again = load_state(&dir).unwrap();
        assert_eq!(again.streams["st_test"].ring.accepted_batches, 3);
        assert_eq!(again.streams["st_test"].ring.batches, 0);
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "no temp files left behind");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_state_is_an_error_not_silently_reset() {
        let dir = temp_dir("corrupt");
        fs::write(state_path(&dir), b"{not json").unwrap();
        assert!(load_state(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn state_lock_is_exclusive_removed_on_drop_and_reacquirable() {
        let dir = temp_dir("lock");
        let lock = acquire_state_lock(&dir).unwrap();
        let lock_path = state_lock_path(&dir);
        assert!(lock_path.exists());
        assert_eq!(
            fs::read_to_string(&lock_path).unwrap(),
            std::process::id().to_string()
        );

        // A competing acquirer must block until the holder drops the lock.
        let waiter_dir = dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _lock = acquire_state_lock(&waiter_dir).unwrap();
            tx.send(()).unwrap();
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(rx.try_recv().is_err(), "lock was acquired while still held");
        drop(lock);
        rx.recv_timeout(Duration::from_secs(2))
            .expect("waiter should acquire after drop");
        handle.join().unwrap();
        assert!(!lock_path.exists(), "lock file must be removed");

        // The same directory can be locked again after release, and no
        // extra files remain.
        let lock = acquire_state_lock(&dir).unwrap();
        drop(lock);
        assert!(!lock_path.exists());
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "unexpected files: {entries:?}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
