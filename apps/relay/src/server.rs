//! Relay application state and protocol service logic (auth, joins, replay
//! protection, in-memory observation ring, long-poll wakeups and persistence).

use crate::auth::*;
use crate::error::ApiError;
use crate::protocol::*;
use crate::store::*;
use anyhow::Context;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_JOIN_TTL_SECS: u64 = 900;
pub const RING_MAX_BATCHES: usize = MAX_RING_BATCHES as usize;
pub const RING_MAX_BYTES: usize = MAX_RING_BYTES as usize;

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize)]
pub struct TokenBundle {
    pub stream_id: String,
    pub label: String,
    pub player: String,
    pub publish_token: String,
    pub join_token: String,
    pub join_expires_at: u64,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StreamInfo {
    pub stream_id: String,
    pub label: String,
    pub player: String,
    pub created_at: u64,
    pub revoked: bool,
    pub join_used: bool,
    pub join_expires_at: u64,
    pub has_subscribe_token: bool,
    pub current_session: Option<String>,
    pub high_water: u64,
    pub retired_sessions: usize,
    pub ring_batches: u32,
    pub ring_bytes: u64,
    pub accepted_batches: u64,
    pub dropped_batches: u64,
}

#[derive(Clone)]
struct RingBatch {
    first_seq: u64,
    /// Compressed envelope as accepted on `POST /batch` (<=64 KiB).  Served
    /// directly to observers without recompressing; ring byte accounting still
    /// uses the decompressed envelope length so the 1 MiB cap semantics are
    /// unchanged.
    wire_deflate: Vec<u8>,
    envelope_len: usize,
}

#[derive(Default)]
struct Ring {
    batches: VecDeque<RingBatch>,
    bytes: usize,
}

impl Ring {
    fn clear(&mut self) {
        self.batches.clear();
        self.bytes = 0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DiskStamp {
    len: u64,
    modified: SystemTime,
}

fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some(DiskStamp {
        len: meta.len(),
        modified,
    })
}

struct Inner {
    persisted: PersistedState,
    rings: HashMap<String, Ring>,
    buckets: HashMap<String, TokenBucket>,
    /// SHA-256 of the last state.json bytes this process wrote or read, used
    /// to pick up out-of-process `stream create/list/revoke` changes.
    last_disk_hash: Option<String>,
    /// Cheap metadata stamp checked before reading/hashing state.json.  `None`
    /// forces the next refresh to read the file (used at startup so the parsed
    /// bytes and cached hash always come from one read).
    last_disk_stamp: Option<DiskStamp>,
}

pub struct AppState {
    inner: Mutex<Inner>,
    cond: Condvar,
    state_dir: Option<PathBuf>,
    #[cfg(test)]
    persist_fail_next: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone)]
pub enum ObserveOutcome {
    Batch {
        envelope_json: Vec<u8>,
        gap: Option<u64>,
        session_changed: bool,
    },
    Heartbeat(Heartbeat),
}

/// Wire-level observe outcome used by the HTTP layer: the retained batch is
/// already zlib-deflated, so it can be returned without recompressing.
#[derive(Debug, Clone)]
pub enum ObserveWireOutcome {
    Batch {
        wire_deflate: Vec<u8>,
        gap: Option<u64>,
        session_changed: bool,
    },
    Heartbeat(Heartbeat),
}

impl AppState {
    /// Open persistent state in `state_dir` (or memory-only when `None`).
    /// Corrupt state is an error, never silently reset.
    pub fn open(state_dir: Option<PathBuf>) -> anyhow::Result<Self> {
        let (persisted, last_disk_hash) = match &state_dir {
            Some(dir) => {
                std::fs::create_dir_all(dir)
                    .map_err(|e| anyhow::anyhow!("create state dir {}: {e}", dir.display()))?;
                let path = state_path(dir);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        let persisted = parse_state_bytes(&bytes)
                            .with_context(|| format!("parse {}", path.display()))?;
                        let hash = sha256_hex(&bytes);
                        (persisted, Some(hash))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        (PersistedState::new(), None)
                    }
                    Err(e) => {
                        return Err(e).with_context(|| format!("read {}", path.display()));
                    }
                }
            }
            None => (PersistedState::new(), None),
        };
        Ok(Self {
            inner: Mutex::new(Inner {
                persisted,
                rings: HashMap::new(),
                buckets: HashMap::new(),
                last_disk_hash,
                // Force the first refresh to read the file once and align the
                // hash/stamp from the same bytes; this avoids a startup
                // load-vs-hash TOCTOU if a CLI writes state concurrently.
                last_disk_stamp: None,
            }),
            cond: Condvar::new(),
            state_dir,
            #[cfg(test)]
            persist_fail_next: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub fn in_memory() -> Self {
        Self::open(None).expect("in-memory state cannot fail")
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, ApiError> {
        self.inner.lock().map_err(|_| ApiError::Internal)
    }

    /// Cross-process writer lock for read-modify-write state mutations.
    fn acquire_file_lock(&self) -> Result<Option<StateLock>, ApiError> {
        match &self.state_dir {
            Some(dir) => acquire_state_lock(dir).map(Some).map_err(|_| ApiError::Internal),
            None => Ok(None),
        }
    }

    fn persist(&self, inner: &mut Inner) -> Result<(), ApiError> {
        #[cfg(test)]
        if self
            .persist_fail_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ApiError::Internal);
        }
        if let Some(dir) = &self.state_dir {
            // Compact JSON is smaller/faster to serialize and parse while
            // keeping the same schema/version and state hygiene.
            let bytes = serde_json::to_vec(&inner.persisted).map_err(|_| ApiError::Internal)?;
            let path = state_path(dir);
            atomic_write(&path, &bytes).map_err(|_| ApiError::Internal)?;
            inner.last_disk_hash = Some(sha256_hex(&bytes));
            inner.last_disk_stamp = disk_stamp(&path);
        }
        Ok(())
    }

    #[cfg(test)]
    fn fail_next_persist(&self) {
        self.persist_fail_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Pick up state changes written by out-of-process stream admin commands
    /// (`stream create`, `stream revoke`).  Returns true when the persisted
    /// stream map changed.  Ring contents stay in memory; live ring counters
    /// are restored from the in-memory ring after loading.
    ///
    /// A cheap metadata check (length + mtime) avoids reading and SHA-256
    /// hashing `state.json` under the global mutex on every request/wakeup.
    fn refresh_from_disk(&self, inner: &mut Inner) -> bool {
        let Some(dir) = &self.state_dir else {
            return false;
        };
        let path = state_path(dir);
        let stamp = disk_stamp(&path);
        if stamp.is_some() && inner.last_disk_stamp == stamp {
            return false;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return false;
        };
        let hash = sha256_hex(&bytes);
        if inner.last_disk_hash.as_deref() == Some(hash.as_str()) {
            inner.last_disk_stamp = stamp;
            return false;
        }
        let Ok(mut loaded) = parse_state_bytes(&bytes) else {
            // Never replace known-good in-memory state with a corrupt file.
            // Remember this stamp so a persistent corrupt file is not re-read
            // on every call; a later atomic write changes the metadata.
            inner.last_disk_stamp = stamp;
            return false;
        };
        for (id, rec) in loaded.streams.iter_mut() {
            if let Some(ring) = inner.rings.get(id) {
                rec.ring.batches = ring.batches.len() as u32;
                rec.ring.bytes = ring.bytes as u64;
            } else {
                rec.ring.batches = 0;
                rec.ring.bytes = 0;
            }
        }
        // Drop rings/buckets for removed or revoked streams.
        inner
            .rings
            .retain(|id, _| loaded.streams.get(id).map(|r| !r.revoked).unwrap_or(false));
        inner.buckets.retain(|id, _| {
            loaded
                .streams
                .get(id)
                .map(|r| !r.revoked)
                .unwrap_or(false)
        });
        inner.persisted = loaded;
        inner.last_disk_hash = Some(hash);
        inner.last_disk_stamp = stamp;
        true
    }

    pub fn create_stream(&self, label: &str, player: &str) -> Result<TokenBundle, ApiError> {
        self.create_stream_with_ttl(label, player, DEFAULT_JOIN_TTL_SECS)
    }

    pub fn create_stream_with_ttl(
        &self,
        label: &str,
        player: &str,
        join_ttl_secs: u64,
    ) -> Result<TokenBundle, ApiError> {
        if !valid_label(label, 128) {
            return Err(ApiError::BadRequest("bad_label"));
        }
        if !valid_label(player, 64) || player.chars().any(|c| c.is_whitespace()) {
            return Err(ApiError::BadRequest("bad_player"));
        }
        let publish_token = random_token("mgp_").map_err(|_| ApiError::Internal)?;
        let join_token = random_token("mgj_").map_err(|_| ApiError::Internal)?;
        let created_at = now_unix();
        let join_expires_at = created_at.saturating_add(join_ttl_secs);

        let _file_lock = self.acquire_file_lock()?;
        let mut inner = self.lock()?;
        self.refresh_from_disk(&mut inner);
        let mut stream_id = random_stream_id().map_err(|_| ApiError::Internal)?;
        while inner.persisted.streams.contains_key(&stream_id) {
            stream_id = random_stream_id().map_err(|_| ApiError::Internal)?;
        }
        let record = StreamRecord {
            label: label.to_string(),
            player: player.to_string(),
            created_at,
            revoked: false,
            publish_sha256: hash_token(&publish_token),
            join_sha256: hash_token(&join_token),
            join_expires_at,
            join_used: false,
            subscribe_sha256: None,
            client_nonce_sha256: None,
            current_session: None,
            retired_sessions: Default::default(),
            ring: RingMeta::default(),
        };
        inner.persisted.streams.insert(stream_id.clone(), record);
        if let Err(e) = self.persist(&mut inner) {
            inner.persisted.streams.remove(&stream_id);
            return Err(e);
        }
        Ok(TokenBundle {
            stream_id,
            label: label.to_string(),
            player: player.to_string(),
            publish_token,
            join_token,
            join_expires_at,
            created_at,
        })
    }

    pub fn list_streams(&self) -> Result<Vec<StreamInfo>, ApiError> {
        let mut inner = self.lock()?;
        if self.refresh_from_disk(&mut inner) {
            self.cond.notify_all();
        }
        Ok(inner
            .persisted
            .streams
            .iter()
            .map(|(id, rec)| {
                let (ring_batches, ring_bytes) = match inner.rings.get(id) {
                    Some(r) => (r.batches.len() as u32, r.bytes as u64),
                    None => (0, 0),
                };
                StreamInfo {
                    stream_id: id.clone(),
                    label: rec.label.clone(),
                    player: rec.player.clone(),
                    created_at: rec.created_at,
                    revoked: rec.revoked,
                    join_used: rec.join_used,
                    join_expires_at: rec.join_expires_at,
                    has_subscribe_token: rec.subscribe_sha256.is_some(),
                    current_session: rec.current_session.as_ref().map(|s| s.session_id.clone()),
                    high_water: rec.current_session.as_ref().map(|s| s.high_water).unwrap_or(0),
                    retired_sessions: rec.retired_sessions.len(),
                    ring_batches,
                    ring_bytes,
                    accepted_batches: rec.ring.accepted_batches,
                    dropped_batches: rec.ring.dropped_batches,
                }
            })
            .collect())
    }

    pub fn revoke_stream(&self, stream_id: &str) -> Result<bool, ApiError> {
        let file_lock = self.acquire_file_lock()?;
        let mut inner = self.lock()?;
        self.refresh_from_disk(&mut inner);
        let previous = inner.persisted.streams.get(stream_id).cloned();
        let (was_revoked, previous_ring) = {
            let Inner {
                persisted,
                rings,
                buckets,
                ..
            } = &mut *inner;
            let Some(rec) = persisted.streams.get_mut(stream_id) else {
                return Ok(false);
            };
            let was_revoked = rec.revoked;
            let previous_ring = rings.get(stream_id).map(|r| {
                (
                    r.batches.iter().cloned().collect::<VecDeque<_>>(),
                    r.bytes,
                )
            });
            rec.revoked = true;
            if let Some(ring) = rings.get_mut(stream_id) {
                ring.clear();
            }
            buckets.remove(stream_id);
            rec.ring.batches = 0;
            rec.ring.bytes = 0;
            (was_revoked, previous_ring)
        };
        if !was_revoked {
            if let Err(e) = self.persist(&mut inner) {
                // Roll back the in-memory revocation on persistence failure.
                if let Some(prev) = previous {
                    inner.persisted.streams.insert(stream_id.to_string(), prev);
                }
                if let Some((batches, bytes)) = previous_ring {
                    let ring = inner.rings.entry(stream_id.to_string()).or_default();
                    ring.batches = batches;
                    ring.bytes = bytes;
                }
                return Err(e);
            }
        }
        drop(inner);
        drop(file_lock);
        // Wake any long-polling observers so they observe the revocation.
        self.cond.notify_all();
        Ok(true)
    }

    fn lookup_join_stream(&self, presented_hash: &str, streams: &std::collections::BTreeMap<String, StreamRecord>) -> Option<String> {
        let mut matched: Option<String> = None;
        for (id, rec) in streams {
            // Scan every record; comparison is constant-time per record.
            if constant_time_eq(presented_hash, &rec.join_sha256) {
                matched = Some(id.clone());
            }
        }
        matched
    }

    /// Exchange a one-time join token for a stream-scoped subscribe token.
    pub fn join(&self, join_token: &str, req: &JoinRequest) -> Result<JoinResponse, ApiError> {
        if req.v != PROTOCOL_VERSION {
            return Err(ApiError::BadRequest("bad_version"));
        }
        if !valid_stream_id(&req.stream_id) {
            return Err(ApiError::BadRequest("bad_stream_id"));
        }
        if !valid_agent_id(&req.agent_id) {
            return Err(ApiError::BadRequest("bad_agent_id"));
        }
        if !valid_client_nonce(&req.client_nonce) {
            return Err(ApiError::BadRequest("bad_client_nonce"));
        }
        if !valid_token(join_token) {
            return Err(ApiError::Unauthorized);
        }

        let _file_lock = self.acquire_file_lock()?;
        let mut inner = self.lock()?;
        self.refresh_from_disk(&mut inner);
        let presented_hash = hash_token(join_token);
        let Some(stream_id) = self.lookup_join_stream(&presented_hash, &inner.persisted.streams) else {
            return Err(ApiError::Unauthorized);
        };
        if req.stream_id != stream_id {
            return Err(ApiError::BadRequest("stream_mismatch"));
        }
        let now = now_unix();
        let Inner { persisted, .. } = &mut *inner;
        let rec = persisted
            .streams
            .get_mut(&stream_id)
            .ok_or(ApiError::Internal)?;
        if rec.revoked {
            return Err(ApiError::Forbidden("revoked"));
        }
        if rec.join_used {
            return Err(ApiError::Forbidden("join_used"));
        }
        if now >= rec.join_expires_at {
            return Err(ApiError::Forbidden("join_expired"));
        }

        let subscribe_token = random_token("mgs_").map_err(|_| ApiError::Internal)?;
        let previous = rec.clone();
        rec.join_used = true;
        rec.subscribe_sha256 = Some(hash_token(&subscribe_token));
        rec.client_nonce_sha256 = Some(hash_token(&req.client_nonce));
        if let Err(e) = self.persist(&mut inner) {
            if let Some(slot) = inner.persisted.streams.get_mut(&stream_id) {
                *slot = previous;
            }
            return Err(e);
        }
        Ok(JoinResponse {
            v: PROTOCOL_VERSION,
            stream_id,
            subscribe_token,
            role: "subscribe".to_string(),
            obs_schema: OBS_SCHEMA,
            obs_version: OBS_VERSION,
        })
    }

    fn authorize_publish<'a>(
        inner: &'a mut Inner,
        stream_id: &str,
        token: &str,
        now_instant: Instant,
    ) -> Result<&'a mut StreamRecord, ApiError> {
        if !valid_token(token) {
            return Err(ApiError::Unauthorized);
        }
        let Inner { persisted, buckets, .. } = inner;
        let rec = persisted
            .streams
            .get_mut(stream_id)
            .ok_or(ApiError::NotFound)?;
        if !verify_token(token, &rec.publish_sha256) {
            return Err(ApiError::Unauthorized);
        }
        if rec.revoked {
            return Err(ApiError::Forbidden("revoked"));
        }
        let bucket = buckets
            .entry(stream_id.to_string())
            .or_insert_with(|| TokenBucket::new(now_instant));
        if !bucket.try_acquire(now_instant) {
            return Err(ApiError::RateLimited);
        }
        Ok(rec)
    }

    /// Validate and accept a compressed envelope batch for `stream_id`.
    pub fn accept_batch(
        &self,
        stream_id: &str,
        publish_token: &str,
        compressed: &[u8],
    ) -> Result<BatchAck, ApiError> {
        self.accept_batch_owned(stream_id, publish_token, compressed.to_vec())
    }

    /// Same as [`accept_batch`] but takes ownership of the compressed request
    /// body so the HTTP layer does not copy it; the accepted bytes are kept in
    /// the ring and served to observers without recompression.
    pub fn accept_batch_owned(
        &self,
        stream_id: &str,
        publish_token: &str,
        compressed: Vec<u8>,
    ) -> Result<BatchAck, ApiError> {
        if !valid_stream_id(stream_id) {
            return Err(ApiError::NotFound);
        }
        let now_instant = Instant::now();

        // Phase 1: authenticate + rate-limit before spending work on
        // decompression/validation.  Only a small lock is held here.
        let player = {
            let mut inner = self.lock()?;
            self.refresh_from_disk(&mut inner);
            let rec = Self::authorize_publish(&mut inner, stream_id, publish_token, now_instant)?;
            rec.player.clone()
        };

        // Phase 2: decompress + parse + validate outside every lock so a
        // large batch never stalls other streams, observers or health checks.
        if compressed.len() > MAX_COMPRESSED_BYTES {
            return Err(ApiError::TooLarge("compressed_too_large"));
        }
        let decompressed = decompress_publish_body(&compressed).map_err(map_protocol_publish)?;
        let envelope_len = decompressed.len();
        let env = parse_envelope(&decompressed).map_err(|_| ApiError::BadRequest("invalid_envelope"))?;
        validate_envelope_for_player(&env, stream_id, &player).map_err(|e| match e.0 {
            "invalid_obs" => ApiError::BadRequest("invalid_obs"),
            "non_contiguous_sequences" => ApiError::BadRequest("non_contiguous_sequences"),
            "stream_mismatch" => ApiError::BadRequest("stream_mismatch"),
            "player_mismatch" => ApiError::BadRequest("player_mismatch"),
            _ => ApiError::BadRequest("invalid_envelope"),
        })?;
        drop(decompressed);

        // Phase 3: serialize state mutation with out-of-process admin
        // commands, refresh (picking up a concurrent revoke), re-check auth
        // and replay/session state, then apply + persist atomically.
        let file_lock = self.acquire_file_lock()?;
        let mut inner = self.lock()?;
        self.refresh_from_disk(&mut inner);

        {
            let rec = inner
                .persisted
                .streams
                .get(stream_id)
                .ok_or(ApiError::NotFound)?;
            if !verify_token(publish_token, &rec.publish_sha256) {
                return Err(ApiError::Unauthorized);
            }
            if rec.revoked {
                return Err(ApiError::Forbidden("revoked"));
            }
        }

        let now = now_unix();
        let session_id = env.session_id.clone();
        let first_seq = env.first_seq;
        let last_seq = env.last_seq;

        enum RingUndo {
            SameSession { popped: Vec<RingBatch> },
            Cleared {
                old_batches: VecDeque<RingBatch>,
                old_bytes: usize,
            },
        }

        let previous_session: Option<SessionRecord>;
        let mut previous_retired: Option<BTreeMap<String, RetiredSession>> = None;
        let previous_ring_meta: RingMeta;
        let previous_ring_bytes: usize;
        let ring_undo: RingUndo;
        let ring_had_entry: bool;

        {
            let Inner {
                persisted, rings, ..
            } = &mut *inner;
            let rec = persisted
                .streams
                .get_mut(stream_id)
                .ok_or(ApiError::NotFound)?;
            ring_had_entry = rings.contains_key(stream_id);
            previous_session = rec.current_session.clone();
            previous_ring_meta = rec.ring.clone();
            previous_ring_bytes = rings.get(stream_id).map(|r| r.bytes).unwrap_or(0);

            let same_session = match rec.current_session.as_ref() {
                Some(cur) if cur.session_id == session_id => {
                    if first_seq <= cur.high_water {
                        return Err(ApiError::Conflict("replay_or_out_of_order"));
                    }
                    true
                }
                Some(cur) => {
                    if rec.retired_sessions.contains_key(&session_id) {
                        return Err(ApiError::Conflict("session_retired"));
                    }
                    let old_id = cur.session_id.clone();
                    let old_hw = cur.high_water;
                    previous_retired = Some(rec.retired_sessions.clone());
                    retire_session(rec, old_id, old_hw, now);
                    rec.current_session = Some(SessionRecord {
                        session_id: session_id.clone(),
                        high_water: 0,
                        started_at: now,
                    });
                    false
                }
                None => {
                    if rec.retired_sessions.contains_key(&session_id) {
                        return Err(ApiError::Conflict("session_retired"));
                    }
                    rec.current_session = Some(SessionRecord {
                        session_id: session_id.clone(),
                        high_water: 0,
                        started_at: now,
                    });
                    false
                }
            };

            if same_session {
                let ring = rings.entry(stream_id.to_string()).or_default();
                ring.batches.push_back(RingBatch {
                    first_seq,
                    wire_deflate: compressed,
                    envelope_len,
                });
                ring.bytes += envelope_len;
                let mut popped = Vec::new();
                while ring.batches.len() > RING_MAX_BATCHES || ring.bytes > RING_MAX_BYTES {
                    let Some(front) = ring.batches.pop_front() else {
                        break;
                    };
                    ring.bytes -= front.envelope_len;
                    popped.push(front);
                }
                ring_undo = RingUndo::SameSession { popped };
            } else {
                // New session resets the ring; move the old batches aside so a
                // persistence failure can restore them exactly.
                let (old_batches, old_bytes) = match rings.get_mut(stream_id) {
                    Some(ring) => {
                        let batches = std::mem::take(&mut ring.batches);
                        let bytes = ring.bytes;
                        ring.bytes = 0;
                        (batches, bytes)
                    }
                    None => (VecDeque::new(), 0),
                };
                let ring = rings.entry(stream_id.to_string()).or_default();
                ring.batches.push_back(RingBatch {
                    first_seq,
                    wire_deflate: compressed,
                    envelope_len,
                });
                ring.bytes = envelope_len;
                // A single validated envelope is <=256 KiB < 1 MiB, so the
                // first batch always fits.
                ring_undo = RingUndo::Cleared {
                    old_batches,
                    old_bytes,
                };
                rec.ring.batches = 0;
                rec.ring.bytes = 0;
            }

            let ring = rings.get(stream_id).expect("ring inserted above");
            rec.ring.max_batches = MAX_RING_BATCHES;
            rec.ring.max_bytes = MAX_RING_BYTES;
            rec.ring.batches = ring.batches.len() as u32;
            rec.ring.bytes = ring.bytes as u64;
            rec.ring.accepted_batches = rec.ring.accepted_batches.saturating_add(1);
            if let RingUndo::SameSession { ref popped } = ring_undo {
                rec.ring.dropped_batches = rec
                    .ring
                    .dropped_batches
                    .saturating_add(popped.len() as u64);
            }
            if let Some(cur) = rec.current_session.as_mut() {
                cur.high_water = last_seq;
            }
        }

        if let Err(e) = self.persist(&mut inner) {
            // Restore the exact pre-batch in-memory state so the publisher can
            // retry after a transient disk/persistence failure.
            {
                let Inner {
                    persisted, rings, ..
                } = &mut *inner;
                if let Some(rec) = persisted.streams.get_mut(stream_id) {
                    rec.current_session = previous_session;
                    rec.ring = previous_ring_meta;
                    if let Some(prev) = previous_retired {
                        rec.retired_sessions = prev;
                    }
                }
                let ring = rings.entry(stream_id.to_string()).or_default();
                match ring_undo {
                    RingUndo::SameSession { popped } => {
                        ring.batches.pop_back();
                        for batch in popped.into_iter().rev() {
                            ring.batches.push_front(batch);
                        }
                        ring.bytes = previous_ring_bytes;
                    }
                    RingUndo::Cleared {
                        old_batches,
                        old_bytes,
                    } => {
                        ring.batches = old_batches;
                        ring.bytes = old_bytes;
                    }
                }
                if !ring_had_entry && ring.batches.is_empty() {
                    rings.remove(stream_id);
                }
            }
            drop(inner);
            drop(file_lock);
            return Err(e);
        }
        drop(inner);
        drop(file_lock);
        self.cond.notify_all();

        Ok(BatchAck {
            ok: true,
            v: PROTOCOL_VERSION,
            stream_id: stream_id.to_string(),
            session_id,
            first_seq,
            last_seq,
            high_water: last_seq,
        })
    }

    fn authorize_subscribe<'a>(
        inner: &'a Inner,
        stream_id: &str,
        token: &str,
    ) -> Result<&'a StreamRecord, ApiError> {
        if !valid_token(token) {
            return Err(ApiError::Unauthorized);
        }
        let rec = inner
            .persisted
            .streams
            .get(stream_id)
            .ok_or(ApiError::NotFound)?;
        let stored = rec.subscribe_sha256.as_deref().ok_or(ApiError::Unauthorized)?;
        if !verify_token(token, stored) {
            return Err(ApiError::Unauthorized);
        }
        if rec.revoked {
            return Err(ApiError::Forbidden("revoked"));
        }
        Ok(rec)
    }

    /// Long-poll for the next retained batch or a heartbeat.
    /// `session` is the cursor's session (None on a first poll); `after` is the
    /// last applied seq within that session.
    pub fn observe(
        &self,
        stream_id: &str,
        subscribe_token: &str,
        after: u64,
        session: Option<&str>,
        wait_ms: u64,
    ) -> Result<ObserveOutcome, ApiError> {
        match self.observe_wire(stream_id, subscribe_token, after, session, wait_ms)? {
            ObserveWireOutcome::Batch {
                wire_deflate,
                gap,
                session_changed,
            } => {
                let envelope_json =
                    decompress_publish_body(&wire_deflate).map_err(|_| ApiError::Internal)?;
                Ok(ObserveOutcome::Batch {
                    envelope_json,
                    gap,
                    session_changed,
                })
            }
            ObserveWireOutcome::Heartbeat(hb) => Ok(ObserveOutcome::Heartbeat(hb)),
        }
    }

    /// Wire-level long-poll used by the HTTP layer: returns the retained
    /// compressed envelope bytes directly so observers do not pay zlib
    /// recompression on every poll.
    pub fn observe_wire(
        &self,
        stream_id: &str,
        subscribe_token: &str,
        after: u64,
        session: Option<&str>,
        wait_ms: u64,
    ) -> Result<ObserveWireOutcome, ApiError> {
        if !valid_stream_id(stream_id) {
            return Err(ApiError::NotFound);
        }
        if wait_ms > MAX_WAIT_MS {
            return Err(ApiError::BadRequest("wait_ms_too_large"));
        }
        if let Some(s) = session {
            if !valid_session_id(s) {
                return Err(ApiError::BadRequest("bad_session"));
            }
        }
        let mut guard = self.lock()?;
        self.refresh_from_disk(&mut guard);
        Self::authorize_subscribe(&guard, stream_id, subscribe_token)?;
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            // Pick up out-of-process admin changes (revoke) as well as state
            // written by this process, then re-check authorization/revocation.
            let _ = self.refresh_from_disk(&mut guard);
            let rec = {
                let Inner { persisted, .. } = &*guard;
                let rec = persisted
                    .streams
                    .get(stream_id)
                    .ok_or(ApiError::NotFound)?;
                if rec.revoked {
                    return Err(ApiError::Forbidden("revoked"));
                }
                rec
            };
            let now = now_unix();
            match rec.current_session.as_ref() {
                None => {
                    if wait_ms == 0 || Instant::now() >= deadline {
                        return Ok(ObserveWireOutcome::Heartbeat(Heartbeat::new(
                            stream_id,
                            session,
                            0,
                            now,
                        )));
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    let (g, _) = self.cond.wait_timeout(guard, remaining).map_err(|_| ApiError::Internal)?;
                    guard = g;
                }
                Some(cur) => {
                    let session_changed = match session {
                        Some(s) => s != cur.session_id,
                        None => true,
                    };
                    let effective_after = if session_changed { 0 } else { after };
                    // Only return batches whose *first* seq is ahead of the
                    // cursor; a mid-batch cursor must not be handed a batch it
                    // would reject as overlapping (which would spin forever).
                    let candidate = guard.rings.get(stream_id).and_then(|r| {
                        r.batches
                            .iter()
                            .find(|b| b.first_seq > effective_after)
                            .map(|b| {
                                let gap = if b.first_seq > effective_after.saturating_add(1) {
                                    b.first_seq - effective_after - 1
                                } else {
                                    0
                                };
                                (b.wire_deflate.clone(), gap)
                            })
                    });
                    if let Some((wire_deflate, gap)) = candidate {
                        return Ok(ObserveWireOutcome::Batch {
                            wire_deflate,
                            gap: (gap > 0).then_some(gap),
                            session_changed,
                        });
                    }
                    if session_changed || wait_ms == 0 || Instant::now() >= deadline {
                        return Ok(ObserveWireOutcome::Heartbeat(Heartbeat::new(
                            stream_id,
                            Some(&cur.session_id),
                            cur.high_water,
                            now,
                        )));
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    let (g, _) = self.cond.wait_timeout(guard, remaining).map_err(|_| ApiError::Internal)?;
                    guard = g;
                }
            }
        }
    }
}

fn map_protocol_publish(e: ProtocolError) -> ApiError {
    match e.0 {
        "compressed_too_large" => ApiError::TooLarge("compressed_too_large"),
        "envelope_too_large" => ApiError::TooLarge("envelope_too_large"),
        "invalid_deflate" => ApiError::BadRequest("invalid_deflate"),
        _ => ApiError::BadRequest("invalid_envelope"),
    }
}

fn retire_session(rec: &mut StreamRecord, session_id: String, last_seq: u64, now: u64) {
    rec.retired_sessions.insert(
        session_id,
        RetiredSession {
            retired_at: now,
            last_seq,
        },
    );
    while rec.retired_sessions.len() > MAX_RETIRED_SESSIONS {
        let oldest = rec
            .retired_sessions
            .iter()
            .min_by(|(ka, va), (kb, vb)| (va.retired_at, *ka).cmp(&(vb.retired_at, *kb)))
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                rec.retired_sessions.remove(&k);
            }
            None => break,
        }
    }
}

/// Parse an `Authorization: Bearer <token>` header value.
pub fn parse_bearer(header: &str) -> Option<&str> {
    let (scheme, token) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    if token.contains(' ') || !valid_token(token) {
        return None;
    }
    Some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{disconnected_state_json, validate_player_state_str};

    fn obs(player: &str, tick: u64) -> String {
        let mut value: serde_json::Value =
            serde_json::from_slice(&disconnected_state_json(player, tick)).unwrap();
        value["player_connected"] = serde_json::json!(false);
        serde_json::to_string(&value).unwrap()
    }

    fn batch(stream: &str, session: &str, first: u64) -> Vec<u8> {
        let env = build_envelope(stream, session, first, None, &[obs("bot", first)]).unwrap();
        compress_envelope(&env).unwrap()
    }

    #[test]
    fn join_expiry_is_enforced() {
        let app = AppState::in_memory();
        let bundle = app.create_stream_with_ttl("lab", "bot", 0).unwrap();
        let req = JoinRequest {
            v: 1,
            stream_id: bundle.stream_id.clone(),
            agent_id: "agent-1".into(),
            client_nonce: "nonce-1".into(),
        };
        assert_eq!(
            app.join(&bundle.join_token, &req).unwrap_err(),
            ApiError::Forbidden("join_expired")
        );
        // Even after failure the token is not consumed but remains expired.
        assert_eq!(
            app.join(&bundle.join_token, &req).unwrap_err(),
            ApiError::Forbidden("join_expired")
        );
    }

    #[test]
    fn tombstone_list_is_capped() {
        let mut rec = StreamRecord {
            label: "lab".into(),
            player: "bot".into(),
            created_at: 0,
            revoked: false,
            publish_sha256: "a".repeat(64),
            join_sha256: "b".repeat(64),
            join_expires_at: 1,
            join_used: false,
            subscribe_sha256: None,
            client_nonce_sha256: None,
            current_session: None,
            retired_sessions: Default::default(),
            ring: RingMeta::default(),
        };
        for i in 0..(MAX_RETIRED_SESSIONS + 10) {
            retire_session(&mut rec, format!("s{i}"), i as u64, i as u64);
        }
        assert_eq!(rec.retired_sessions.len(), MAX_RETIRED_SESSIONS);
        assert!(rec.retired_sessions.contains_key(&format!("s{}", MAX_RETIRED_SESSIONS + 9)));
        assert!(!rec.retired_sessions.contains_key("s0"));
    }

    #[test]
    fn parse_bearer_is_strict() {
        assert_eq!(parse_bearer("Bearer mgp_abcdefghijklmnop"), Some("mgp_abcdefghijklmnop"));
        assert_eq!(parse_bearer("bearer mgp_abcdefghijklmnop"), Some("mgp_abcdefghijklmnop"));
        assert_eq!(parse_bearer("Bearer  mgp_abcdefghijklmnop"), None);
        assert_eq!(parse_bearer("Basic mgp_abcdefghijklmnop"), None);
        assert_eq!(parse_bearer("Bearer short"), None);
        assert_eq!(parse_bearer("Bearer mgp_abcdefghijklmnop "), None);
    }

    #[test]
    fn service_layer_accepts_valid_batch_and_validates_player_name() {
        let app = AppState::in_memory();
        let bundle = app.create_stream("lab", "bot").unwrap();
        let wire = batch(&bundle.stream_id, "s1", 1);
        let ack = app
            .accept_batch(&bundle.stream_id, &bundle.publish_token, &wire)
            .unwrap();
        assert_eq!(ack.high_water, 1);

        // Envelope for another configured player is rejected with 400.
        let env = build_envelope(&bundle.stream_id, "s1", 2, None, &[obs("eve", 2)]).unwrap();
        let wire = compress_envelope(&env).unwrap();
        assert_eq!(
            app.accept_batch(&bundle.stream_id, &bundle.publish_token, &wire)
                .unwrap_err(),
            ApiError::BadRequest("player_mismatch")
        );
        let _ = validate_player_state_str(&obs("bot", 1)).unwrap();
    }

    fn temp_state_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ferncove_relay_server_{tag}_{}_{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn join_subscribe(app: &AppState, bundle: &TokenBundle) -> String {
        let req = JoinRequest {
            v: PROTOCOL_VERSION,
            stream_id: bundle.stream_id.clone(),
            agent_id: "agent-1".into(),
            client_nonce: "nonce-1".into(),
        };
        app.join(&bundle.join_token, &req)
            .unwrap()
            .subscribe_token
    }

    #[test]
    fn persist_failure_rolls_back_batch_session_and_ring() {
        let dir = temp_state_dir("rollback");
        {
            let app = AppState::open(Some(dir.clone())).unwrap();
            let b = app.create_stream("lab", "bot").unwrap();
            let sub = join_subscribe(&app, &b);

            let w1 = batch(&b.stream_id, "s1", 1);
            app.accept_batch(&b.stream_id, &b.publish_token, &w1)
                .unwrap();
            let w2 = batch(&b.stream_id, "s1", 2);

            app.fail_next_persist();
            assert_eq!(
                app.accept_batch(&b.stream_id, &b.publish_token, &w2)
                    .unwrap_err(),
                ApiError::Internal
            );
            let infos = app.list_streams().unwrap();
            let info = infos.iter().find(|s| s.stream_id == b.stream_id).unwrap();
            assert_eq!(info.high_water, 1);
            assert_eq!(info.ring_batches, 1);
            assert_eq!(info.accepted_batches, 1);
            assert_eq!(info.current_session.as_deref(), Some("s1"));
            match app
                .observe(&b.stream_id, &sub, 1, Some("s1"), 0)
                .unwrap()
            {
                ObserveOutcome::Heartbeat(hb) => assert_eq!(hb.high_water, 1),
                other => panic!("rolled-back batch must not be observable: {other:?}"),
            }

            // Retrying the same batch now succeeds (high-water was restored).
            assert_eq!(
                app.accept_batch(&b.stream_id, &b.publish_token, &w2)
                    .unwrap()
                    .high_water,
                2
            );

            // A new session clears the ring and retires the old session; if
            // persistence fails both must be restored exactly.
            let w_new = batch(&b.stream_id, "s2", 1);
            app.fail_next_persist();
            assert_eq!(
                app.accept_batch(&b.stream_id, &b.publish_token, &w_new)
                    .unwrap_err(),
                ApiError::Internal
            );
            let infos = app.list_streams().unwrap();
            let info = infos.iter().find(|s| s.stream_id == b.stream_id).unwrap();
            assert_eq!(info.high_water, 2);
            assert_eq!(info.current_session.as_deref(), Some("s1"));
            assert_eq!(info.retired_sessions, 0);
            assert_eq!(info.ring_batches, 2);
            assert_eq!(info.accepted_batches, 2);
            assert_eq!(
                app.accept_batch(&b.stream_id, &b.publish_token, &w_new)
                    .unwrap()
                    .high_water,
                1
            );
            let infos = app.list_streams().unwrap();
            let info = infos.iter().find(|s| s.stream_id == b.stream_id).unwrap();
            assert_eq!(info.current_session.as_deref(), Some("s2"));
            assert_eq!(info.retired_sessions, 1);
            assert_eq!(info.ring_batches, 1);
            assert_eq!(info.accepted_batches, 3);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mid_batch_cursor_skips_overlap_and_serves_stored_wire_bytes() {
        let app = AppState::in_memory();
        let b = app.create_stream("lab", "bot").unwrap();
        let sub = join_subscribe(&app, &b);

        let raws: Vec<String> = (1..=3).map(|t| obs("bot", t)).collect();
        let env = build_envelope(&b.stream_id, "s1", 1, None, &raws).unwrap();
        let wire = compress_envelope(&env).unwrap();
        app.accept_batch(&b.stream_id, &b.publish_token, &wire)
            .unwrap();

        // Cursor in the middle of the retained batch (after=1) must not be
        // handed the overlapping 1..=3 batch (which the client would reject
        // and re-poll forever).
        match app
            .observe_wire(&b.stream_id, &sub, 1, Some("s1"), 0)
            .unwrap()
        {
            ObserveWireOutcome::Heartbeat(hb) => assert_eq!(hb.high_water, 3),
            other => panic!("expected heartbeat for mid-batch cursor, got {other:?}"),
        }

        let raws2: Vec<String> = (4..=5).map(|t| obs("bot", t)).collect();
        let env2 = build_envelope(&b.stream_id, "s1", 4, None, &raws2).unwrap();
        let wire2 = compress_envelope(&env2).unwrap();
        app.accept_batch(&b.stream_id, &b.publish_token, &wire2)
            .unwrap();

        match app
            .observe_wire(&b.stream_id, &sub, 1, Some("s1"), 0)
            .unwrap()
        {
            ObserveWireOutcome::Batch {
                wire_deflate,
                gap,
                session_changed,
            } => {
                assert_eq!(wire_deflate, wire2, "stored wire bytes served verbatim");
                assert_eq!(gap, Some(2));
                assert!(!session_changed);
            }
            other => panic!("expected next batch, got {other:?}"),
        }

        // Exact cursor uses no gap and legacy observe returns the original
        // decompressed envelope JSON.
        match app
            .observe(&b.stream_id, &sub, 3, Some("s1"), 0)
            .unwrap()
        {
            ObserveOutcome::Batch {
                envelope_json,
                gap,
                session_changed,
            } => {
                assert_eq!(envelope_json, decompress_publish_body(&wire2).unwrap());
                assert_eq!(gap, None);
                assert!(!session_changed);
            }
            other => panic!("expected batch, got {other:?}"),
        }
    }

    #[test]
    fn out_of_process_create_and_revoke_are_seen_and_not_overwritten() {
        let dir = temp_state_dir("oop");
        {
            let a = AppState::open(Some(dir.clone())).unwrap();
            let b_app = AppState::open(Some(dir.clone())).unwrap();

            let s1 = a.create_stream("lab-a", "bot").unwrap();
            assert!(b_app
                .list_streams()
                .unwrap()
                .iter()
                .any(|s| s.stream_id == s1.stream_id));

            let s2 = b_app.create_stream("lab-b", "bot").unwrap();
            assert!(a
                .list_streams()
                .unwrap()
                .iter()
                .any(|s| s.stream_id == s2.stream_id));

            assert!(b_app.revoke_stream(&s1.stream_id).unwrap());
            let wire = batch(&s1.stream_id, "s1", 1);
            assert_eq!(
                a.accept_batch(&s1.stream_id, &s1.publish_token, &wire)
                    .unwrap_err(),
                ApiError::Forbidden("revoked")
            );
            let on_disk = load_state(&dir).unwrap();
            assert!(on_disk.streams.get(&s1.stream_id).unwrap().revoked);
            assert!(!on_disk.streams.get(&s2.stream_id).unwrap().revoked);

            // A stream created out-of-process is usable by the running app.
            let wire2 = batch(&s2.stream_id, "s2", 1);
            assert_eq!(
                a.accept_batch(&s2.stream_id, &s2.publish_token, &wire2)
                    .unwrap()
                    .high_water,
                1
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
