//! Pairing (`join`) and observation-mirroring (`observe`) client logic.

use crate::auth::{random_bytes, valid_stream_id, valid_token};
use crate::protocol::*;
use crate::store::atomic_write;
use crate::validate::disconnected_state_json;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use url::Url;

const MAX_JOIN_RESPONSE_BYTES: usize = 16 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
const MAX_HEARTBEAT_BYTES: usize = 64 * 1024;
const MAX_BACKOFF_MS: u64 = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(default = "default_v")]
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    pub stream_id: String,
    pub subscribe_token: String,
}

fn default_v() -> u32 {
    PROTOCOL_VERSION
}

/// Validate and normalize a relay base URL. Plain HTTP is accepted only for
/// loopback hosts so bearer tokens never travel in clear text off-machine.
pub fn normalize_relay_url(relay: &str) -> Result<String> {
    let url = Url::parse(relay.trim()).context("invalid relay URL")?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("relay URL must not contain credentials");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("relay URL must not contain a query or fragment");
    }
    if !(url.path().is_empty() || url.path() == "/") {
        bail!("relay URL must be an origin such as https://relay.example:8787");
    }
    let host = url.host_str().ok_or_else(|| anyhow!("relay URL has no host"))?;
    match url.scheme() {
        "https" => {}
        "http" => {
            let loopback = host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(|c| c == '[' || c == ']')
                    .parse::<IpAddr>()
                    .map(|ip| ip.is_loopback())
                    .unwrap_or(false);
            if !loopback {
                bail!("plain http relay URLs are allowed only for loopback dev mode; use https");
            }
        }
        other => bail!("unsupported relay URL scheme {other:?}"),
    }
    let mut normalized = url;
    normalized.set_path("");
    normalized.set_query(None);
    normalized.set_fragment(None);
    Ok(normalized.as_str().trim_end_matches('/').to_string())
}

fn sanitize_code(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect()
}

fn error_code_from_body(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let code = v.get("error")?.as_str()?;
    let clean = sanitize_code(code);
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn read_capped<R: Read>(r: &mut R, max: usize) -> std::result::Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(max.min(4096));
    let mut limited = r.by_ref().take((max as u64) + 1);
    limited
        .read_to_end(&mut out)
        .map_err(|e| format!("read_error: {}", e.kind()))?;
    if out.len() > max {
        return Err("response_too_large".to_string());
    }
    Ok(out)
}

fn client_agent(wait_ms: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(5))
        .timeout_write(Duration::from_secs(5))
        .timeout_read(Duration::from_millis(wait_ms.saturating_add(5_000)))
        .build()
}

/// Exchange a one-time join token for a stream-scoped subscribe token.
pub fn join_and_save(
    relay: &str,
    stream_id: &str,
    join_token: &str,
    agent_id: &str,
    client_nonce: &str,
    cred_out: &Path,
) -> Result<Credentials> {
    if !valid_stream_id(stream_id) {
        bail!("invalid --stream-id");
    }
    if !valid_token(join_token) {
        bail!("join token has invalid format");
    }
    let base = normalize_relay_url(relay)?;
    let req = JoinRequest {
        v: PROTOCOL_VERSION,
        stream_id: stream_id.to_string(),
        agent_id: agent_id.to_string(),
        client_nonce: client_nonce.to_string(),
    };
    let body = serde_json::to_vec(&req)?;
    let agent = client_agent(5_000);
    let url = format!("{base}/v1/join");
    let resp = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {join_token}"))
        .set("Content-Type", "application/json")
        .send_bytes(&body);
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, resp)) => {
            let mut r = resp.into_reader();
            let body = read_capped(&mut r, MAX_ERROR_BODY_BYTES).unwrap_or_default();
            let detail = error_code_from_body(&body).unwrap_or_else(|| "request_failed".to_string());
            bail!("join failed: HTTP {code} ({detail})");
        }
        Err(ureq::Error::Transport(t)) => bail!("join failed: relay unreachable ({})", t.kind()),
    };
    let status = resp.status();
    let mut reader = resp.into_reader();
    let raw = read_capped(&mut reader, MAX_JOIN_RESPONSE_BYTES)
        .map_err(|e| anyhow!("join failed: {e}"))?;
    if status != 200 {
        let detail = error_code_from_body(&raw).unwrap_or_else(|| "request_failed".to_string());
        bail!("join failed: HTTP {status} ({detail})");
    }
    let parsed: JoinResponse = serde_json::from_slice(&raw).context("join response JSON")?;
    if parsed.v != PROTOCOL_VERSION
        || parsed.role != "subscribe"
        || parsed.obs_schema != OBS_SCHEMA
        || parsed.obs_version != OBS_VERSION
    {
        bail!("join response has unexpected protocol fields");
    }
    if parsed.stream_id != stream_id {
        bail!("join response stream_id mismatch");
    }
    if !valid_token(&parsed.subscribe_token) || !parsed.subscribe_token.starts_with("mgs_") {
        bail!("join response subscribe token has invalid format");
    }
    let creds = Credentials {
        v: PROTOCOL_VERSION,
        relay: Some(base),
        stream_id: stream_id.to_string(),
        subscribe_token: parsed.subscribe_token,
    };
    let mut bytes = serde_json::to_vec_pretty(&creds)?;
    bytes.push(b'\n');
    atomic_write(cred_out, &bytes).with_context(|| format!("write cred file {}", cred_out.display()))?;
    Ok(creds)
}

pub fn load_credentials(path: &Path, expected_stream: &str) -> Result<Credentials> {
    let bytes = fs::read(path).with_context(|| format!("read cred file {}", path.display()))?;
    if bytes.len() > 4096 {
        bail!("cred file too large");
    }
    let creds: Credentials = serde_json::from_slice(&bytes).context("parse cred file JSON")?;
    if creds.v != PROTOCOL_VERSION {
        bail!("unsupported cred file version");
    }
    if creds.stream_id != expected_stream {
        bail!("cred file stream_id does not match --stream-id");
    }
    if !valid_token(&creds.subscribe_token) {
        bail!("cred file subscribe token has invalid format");
    }
    Ok(creds)
}

#[derive(Debug, Clone)]
pub struct ObserverConfig {
    pub relay: String,
    pub stream_id: String,
    pub subscribe_token: String,
    pub state_out: PathBuf,
    pub wait_ms: u64,
    pub stale_ms: u64,
    pub once: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnceOutcome {
    Mirrored,
    Disconnected(String),
}

enum WireResponse {
    Batch {
        json: Vec<u8>,
        gap: Option<u64>,
        session_changed: bool,
    },
    Heartbeat(Heartbeat),
}

enum FetchError {
    Transport(String),
    Http(u16, Option<String>),
    Protocol(&'static str),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Transport(k) => write!(f, "transport error ({k})"),
            FetchError::Http(code, detail) => match detail {
                Some(d) => write!(f, "HTTP {code} ({d})"),
                None => write!(f, "HTTP {code}"),
            },
            FetchError::Protocol(c) => write!(f, "protocol error ({c})"),
        }
    }
}

pub struct Observer {
    cfg: ObserverConfig,
    base: String,
    agent: ureq::Agent,
    session: Option<String>,
    cursor: u64,
    last_valid: Option<Instant>,
    mirrored_connected: bool,
    last_player: String,
    last_tick: u64,
}

impl Observer {
    pub fn new(cfg: ObserverConfig) -> Result<Self> {
        let base = normalize_relay_url(&cfg.relay)?;
        if !valid_stream_id(&cfg.stream_id) {
            bail!("invalid stream id");
        }
        if !valid_token(&cfg.subscribe_token) {
            bail!("invalid subscribe token");
        }
        if cfg.wait_ms > MAX_WAIT_MS {
            bail!("--wait-ms must be <= {MAX_WAIT_MS}");
        }
        if cfg.stale_ms == 0 {
            bail!("--stale-ms must be > 0");
        }
        if !cfg.once && cfg.wait_ms == 0 {
            bail!("--wait-ms must be > 0 unless --once is used");
        }
        let agent = client_agent(cfg.wait_ms);
        Ok(Self {
            cfg,
            base,
            agent,
            session: None,
            cursor: 0,
            last_valid: None,
            mirrored_connected: false,
            last_player: String::new(),
            last_tick: 0,
        })
    }

    fn log(&self, msg: &str) {
        eprintln!("ferncove-relay observe: {msg}");
    }

    fn write_disconnected(&mut self) -> Result<()> {
        let bytes = disconnected_state_json(&self.last_player, self.last_tick);
        atomic_write(&self.cfg.state_out, &bytes)
            .with_context(|| format!("write state {}", self.cfg.state_out.display()))?;
        self.mirrored_connected = false;
        Ok(())
    }

    fn fetch_once(&mut self, request_wait_ms: u64) -> std::result::Result<WireResponse, FetchError> {
        let mut url = format!(
            "{}/v1/streams/{}/observations?after={}&wait_ms={}",
            self.base, self.cfg.stream_id, self.cursor, request_wait_ms
        );
        if let Some(session) = &self.session {
            url.push_str("&session=");
            url.push_str(session);
        }
        let result = self
            .agent
            .get(&url)
            .set("Authorization", &format!("Bearer {}", self.cfg.subscribe_token))
            .call();
        let resp = match result {
            Ok(r) => r,
            Err(ureq::Error::Status(code, resp)) => {
                let mut r = resp.into_reader();
                let body = read_capped(&mut r, MAX_HEARTBEAT_BYTES).unwrap_or_default();
                let detail = error_code_from_body(&body);
                return Err(FetchError::Http(code, detail));
            }
            Err(ureq::Error::Transport(t)) => return Err(FetchError::Transport(t.kind().to_string())),
        };
        let status = resp.status();
        if status != 200 {
            return Err(FetchError::Http(status, None));
        }
        let encoding = resp.header("X-Ferncove-Encoding").map(|s| s.to_ascii_lowercase());
        let gap_header = match resp.header("X-Ferncove-Gap") {
            Some(v) => Some(v.parse::<u64>().map_err(|_| FetchError::Protocol("bad_gap_header"))?),
            None => None,
        };
        let session_changed = resp.header("X-Ferncove-Session-Changed") == Some("1");
        let mut reader = resp.into_reader();
        match encoding.as_deref() {
            Some("deflate") => {
                let body = read_capped(&mut reader, MAX_RESPONSE_COMPRESSED_BYTES)
                    .map_err(|_| FetchError::Protocol("response_too_large"))?;
                let json = decompress_response_body(&body).map_err(|e| FetchError::Protocol(e.0))?;
                Ok(WireResponse::Batch {
                    json,
                    gap: gap_header,
                    session_changed,
                })
            }
            None => {
                let body = read_capped(&mut reader, MAX_HEARTBEAT_BYTES)
                    .map_err(|_| FetchError::Protocol("response_too_large"))?;
                let hb: Heartbeat = serde_json::from_slice(&body)
                    .map_err(|_| FetchError::Protocol("invalid_heartbeat"))?;
                hb.validate(&self.cfg.stream_id)
                    .map_err(|e| FetchError::Protocol(e.0))?;
                Ok(WireResponse::Heartbeat(hb))
            }
            Some(_) => Err(FetchError::Protocol("unsupported_encoding")),
        }
    }

    fn process_batch(
        &mut self,
        json: &[u8],
        gap_header: Option<u64>,
        _session_changed_header: bool,
    ) -> std::result::Result<bool, String> {
        // Validate envelope structure and EVERY snapshot before touching the
        // mirror or cursors.  The latest snapshot's player/tick come from the
        // same parse (no second JSON parse of the mirrored raw bytes).
        let (env, player, tick) =
            decode_and_validate_envelope_with_meta(json, &self.cfg.stream_id)
                .map_err(|e| format!("invalid_envelope: {}", e.0))?;
        let session_is_new = self.session.as_deref() != Some(env.session_id.as_str());
        if session_is_new {
            self.session = Some(env.session_id.clone());
            self.cursor = 0;
        }
        if env.first_seq <= self.cursor {
            return Ok(false);
        }
        let computed_gap = env.first_seq.saturating_sub(self.cursor).saturating_sub(1);
        let gap = gap_header.unwrap_or(0).max(computed_gap);
        if gap > 0 {
            self.log(&format!(
                "gap={gap} seq={}..{} session={}",
                env.first_seq, env.last_seq, env.session_id
            ));
        }
        let latest = env.snapshots.last().ok_or_else(|| "invalid_envelope".to_string())?;
        let raw = latest.obs.get();
        // Preserve the raw observation JSON bytes verbatim; no relay metadata.
        atomic_write(&self.cfg.state_out, raw.as_bytes())
            .map_err(|e| format!("state write failed: {e}"))?;
        self.last_player = player;
        self.last_tick = tick;
        self.cursor = env.last_seq;
        self.last_valid = Some(Instant::now());
        self.mirrored_connected = true;
        Ok(true)
    }

    fn process_heartbeat(&mut self, hb: &Heartbeat) -> std::result::Result<(), String> {
        hb.validate(&self.cfg.stream_id)
            .map_err(|e| format!("invalid_heartbeat: {}", e.0))?;
        if let Some(hs) = &hb.session_id {
            if self.session.as_deref() != Some(hs.as_str()) {
                self.session = Some(hs.clone());
                self.cursor = 0;
            } else if hb.high_water < self.cursor {
                // Server's high-water is behind our cursor: re-sync from it.
                self.cursor = hb.high_water;
            }
        }
        Ok(())
    }

    pub fn run_once(&mut self) -> Result<OnceOutcome> {
        let wait = self.cfg.wait_ms;
        match self.fetch_once(wait) {
            Ok(WireResponse::Batch {
                json,
                gap,
                session_changed,
            }) => match self.process_batch(&json, gap, session_changed) {
                Ok(true) => Ok(OnceOutcome::Mirrored),
                Ok(false) => {
                    self.write_disconnected()?;
                    Ok(OnceOutcome::Disconnected("no_new_snapshot".into()))
                }
                Err(e) => {
                    self.log(&format!("invalid_data: {e}"));
                    self.write_disconnected()?;
                    Ok(OnceOutcome::Disconnected(e))
                }
            },
            Ok(WireResponse::Heartbeat(hb)) => {
                if let Err(e) = self.process_heartbeat(&hb) {
                    self.log(&format!("invalid_heartbeat: {e}"));
                }
                self.write_disconnected()?;
                Ok(OnceOutcome::Disconnected("heartbeat".into()))
            }
            Err(e) => {
                self.log(&format!("relay_error: {e}"));
                self.write_disconnected()?;
                Ok(OnceOutcome::Disconnected(e.to_string()))
            }
        }
    }

    pub fn run(&mut self, stop: &AtomicBool) -> Result<()> {
        // Until a valid observation arrives, the mirror reflects "not connected".
        self.write_disconnected()?;
        let mut backoff_ms: u64 = 200;
        while !stop.load(Ordering::Relaxed) {
            if self.mirrored_connected {
                if let Some(last) = self.last_valid {
                    if last.elapsed() >= Duration::from_millis(self.cfg.stale_ms) {
                        self.log("stale observation; writing disconnected state");
                        self.write_disconnected()?;
                    }
                }
            }
            let mut req_wait = self.cfg.wait_ms;
            if self.mirrored_connected {
                if let Some(last) = self.last_valid {
                    let stale = Duration::from_millis(self.cfg.stale_ms);
                    let remaining = stale.saturating_sub(last.elapsed());
                    let rem_ms = remaining.as_millis().min(u64::MAX as u128) as u64;
                    if rem_ms > 0 {
                        req_wait = req_wait.min(rem_ms);
                    } else {
                        req_wait = req_wait.min(1);
                    }
                }
            }
            match self.fetch_once(req_wait) {
                Ok(WireResponse::Batch {
                    json,
                    gap,
                    session_changed,
                }) => match self.process_batch(&json, gap, session_changed) {
                    Ok(true) => {
                        backoff_ms = 200;
                    }
                    Ok(false) => {
                        // No-progress response (e.g. a cursor edge case): add a
                        // small interruptible pause instead of hot-looping.
                        if sleep_interruptible(50, stop) {
                            break;
                        }
                    }
                    Err(e) => {
                        self.log(&format!("invalid_data: {e}"));
                        if self.mirrored_connected {
                            self.write_disconnected()?;
                        }
                        if sleep_interruptible(backoff_ms, stop) {
                            break;
                        }
                        backoff_ms = (backoff_ms * 2).min(MAX_BACKOFF_MS);
                    }
                },
                Ok(WireResponse::Heartbeat(hb)) => {
                    if let Err(e) = self.process_heartbeat(&hb) {
                        self.log(&format!("invalid_heartbeat: {e}"));
                        if self.mirrored_connected {
                            self.write_disconnected()?;
                        }
                    }
                    backoff_ms = 200;
                }
                Err(e) => {
                    self.log(&format!("relay_error: {e}"));
                    if self.mirrored_connected {
                        self.write_disconnected()?;
                    }
                    if sleep_interruptible(backoff_ms, stop) {
                        break;
                    }
                    backoff_ms = (backoff_ms * 2).min(MAX_BACKOFF_MS);
                }
            }
            if self.mirrored_connected {
                if let Some(last) = self.last_valid {
                    if last.elapsed() >= Duration::from_millis(self.cfg.stale_ms) {
                        self.log("stale observation; writing disconnected state");
                        self.write_disconnected()?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn sleep_interruptible(ms: u64, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let remain = deadline.saturating_duration_since(Instant::now());
        thread::sleep(remain.min(Duration::from_millis(20)));
    }
    stop.load(Ordering::Relaxed)
}

/// Generate default agent id / client nonce for the CLI `join` command.
pub fn default_agent_id() -> String {
    "ferncove-observer".to_string()
}

pub fn random_client_nonce() -> Result<String> {
    Ok(hex::encode(random_bytes(16).context("random nonce")?))
}

/// Developer loopback helper: publish one raw state JSON document using the
/// publish token (never part of the Luanti mod; the mod speaks HTTPS directly).
pub fn publish_once(
    relay: &str,
    stream_id: &str,
    publish_token: &str,
    session_id: &str,
    first_seq: u64,
    obs_json: &str,
) -> Result<BatchAck> {
    if !valid_stream_id(stream_id) || !valid_token(publish_token) {
        bail!("invalid stream id or publish token");
    }
    let raw = fs::read_to_string(obs_json).with_context(|| format!("read {obs_json}"))?;
    let base = normalize_relay_url(relay)?;
    let env = build_envelope(stream_id, session_id, first_seq, None, &[raw])
        .map_err(|e| anyhow!("build envelope: {e}"))?;
    let wire = compress_envelope(&env).map_err(|e| anyhow!("compress envelope: {e}"))?;
    let url = format!("{base}/v1/streams/{stream_id}/batch");
    let agent = client_agent(5_000);
    let resp = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {publish_token}"))
        .set("Content-Type", "application/vnd.ferncove.envelope+json")
        .set("X-Ferncove-Encoding", "deflate")
        .send_bytes(&wire);
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, resp)) => {
            let mut r = resp.into_reader();
            let body = read_capped(&mut r, MAX_ERROR_BODY_BYTES).unwrap_or_default();
            let detail = error_code_from_body(&body).unwrap_or_else(|| "request_failed".into());
            bail!("publish failed: HTTP {code} ({detail})");
        }
        Err(ureq::Error::Transport(t)) => bail!("publish failed: relay unreachable ({})", t.kind()),
    };
    let mut reader = resp.into_reader();
    let raw = read_capped(&mut reader, MAX_JOIN_RESPONSE_BYTES).map_err(|e| anyhow!("{e}"))?;
    serde_json::from_slice::<BatchAck>(&raw).context("batch ack JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_url_requires_tls_off_loopback() {
        assert_eq!(
            normalize_relay_url("https://relay.example:8787/").unwrap(),
            "https://relay.example:8787"
        );
        assert_eq!(
            normalize_relay_url("http://127.0.0.1:8787").unwrap(),
            "http://127.0.0.1:8787"
        );
        assert_eq!(
            normalize_relay_url("http://localhost:8787/").unwrap(),
            "http://localhost:8787"
        );
        assert_eq!(
            normalize_relay_url("http://[::1]:8787").unwrap(),
            "http://[::1]:8787"
        );
        assert!(normalize_relay_url("http://relay.example:8787").is_err());
        assert!(normalize_relay_url("http://192.168.1.5:8787").is_err());
        assert!(normalize_relay_url("https://user:pw@relay.example").is_err());
        assert!(normalize_relay_url("https://relay.example/path").is_err());
        assert!(normalize_relay_url("ftp://relay.example").is_err());
    }

    #[test]
    fn observer_config_rejects_zero_stale_and_continuous_zero_wait() {
        let cfg = |wait_ms: u64, stale_ms: u64, once: bool| ObserverConfig {
            relay: "http://127.0.0.1:8787".into(),
            stream_id: crate::auth::random_stream_id().unwrap(),
            subscribe_token: format!("mgs_{}", "a".repeat(43)),
            state_out: PathBuf::from("unused-state.json"),
            wait_ms,
            stale_ms,
            once,
        };

        let err = Observer::new(cfg(1000, 0, false)).err().unwrap();
        assert!(format!("{err:#}").contains("--stale-ms must be > 0"));

        let err = Observer::new(cfg(0, 1000, false)).err().unwrap();
        assert!(format!("{err:#}").contains("--wait-ms must be > 0 unless --once is used"));

        let err = Observer::new(cfg(MAX_WAIT_MS + 1, 1000, false))
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("--wait-ms must be <="));

        // `--once --wait-ms 0` is a valid single immediate poll.
        assert!(Observer::new(cfg(0, 1000, true)).is_ok());
        assert!(Observer::new(cfg(250, 1000, false)).is_ok());
    }
}
