//! End-to-end tests for the relay server, protocol caps, persistence,
//! state hygiene, the observer mirror and loopback long-polling.

use ferncove_relay::auth::{hash_token, random_token};
use ferncove_relay::client::{
    join_and_save, load_credentials, Observer, ObserverConfig, OnceOutcome,
};
use ferncove_relay::http::{LogSink, RelayServer, ServerConfig};
use ferncove_relay::protocol::*;
use ferncove_relay::server::{AppState, TokenBundle};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn unique(tag: &str) -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("ferncove_relay_test_{tag}_{}_{}", std::process::id(), n)
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(unique(tag));
    fs::create_dir_all(&d).unwrap();
    d
}

fn temp_file(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{}.json", unique(tag)))
}

fn start_in_memory(log: Option<LogSink>) -> RelayServer {
    let mut cfg = ServerConfig::new("127.0.0.1:0");
    cfg.log = log;
    RelayServer::start(cfg).unwrap()
}

fn start_persistent(dir: PathBuf, log: Option<LogSink>) -> RelayServer {
    let mut cfg = ServerConfig::new("127.0.0.1:0");
    cfg.state_dir = Some(dir);
    cfg.log = log;
    RelayServer::start(cfg).unwrap()
}

fn base_of(s: &RelayServer) -> String {
    format!("http://{}", s.addr())
}

fn agent_long() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(15))
        .timeout_write(Duration::from_secs(5))
        .build()
}

fn read_body(resp: ureq::Response) -> Vec<u8> {
    let mut r = resp.into_reader();
    let mut out = Vec::new();
    r.read_to_end(&mut out).unwrap();
    out
}

fn headers_of(resp: &ureq::Response) -> HashMap<String, String> {
    let mut hs = HashMap::new();
    for name in [
        "cache-control",
        "content-type",
        "x-ferncove-encoding",
        "x-ferncove-gap",
        "x-ferncove-session-changed",
        "www-authenticate",
    ] {
        if let Some(v) = resp.header(name) {
            hs.insert(name.to_string(), v.to_string());
        }
    }
    hs
}

fn response_parts(resp: ureq::Response) -> (u16, HashMap<String, String>, Vec<u8>) {
    let status = resp.status();
    let hs = headers_of(&resp);
    let body = read_body(resp);
    (status, hs, body)
}

fn call_parts(resp: Result<ureq::Response, ureq::Error>) -> (u16, HashMap<String, String>, Vec<u8>) {
    match resp {
        Ok(r) => response_parts(r),
        Err(ureq::Error::Status(_, r)) => response_parts(r),
        Err(ureq::Error::Transport(t)) => panic!("transport error: {}", t.kind()),
    }
}

fn create(app: &AppState) -> TokenBundle {
    app.create_stream("lab", "bot").unwrap()
}

fn post_auth(
    agent: &ureq::Agent,
    url: &str,
    token: Option<&str>,
    content_type: &str,
    body: &[u8],
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut req = agent.post(url).set("Content-Type", content_type);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    call_parts(req.send_bytes(body))
}

fn post_json(
    agent: &ureq::Agent,
    url: &str,
    token: Option<&str>,
    value: &Value,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let body = serde_json::to_vec(value).unwrap();
    post_auth(agent, url, token, "application/json", &body)
}

fn json_value(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

fn error_code(body: &[u8]) -> String {
    json_value(body)["error"].as_str().unwrap_or("").to_string()
}

fn join_call(
    agent: &ureq::Agent,
    base: &str,
    stream_id: &str,
    token: &str,
    nonce: &str,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let body = json!({
        "v": 1,
        "stream_id": stream_id,
        "agent_id": "test-agent",
        "client_nonce": nonce,
    });
    post_json(agent, &format!("{base}/v1/join"), Some(token), &body)
}

fn join_ok(agent: &ureq::Agent, base: &str, b: &TokenBundle) -> String {
    let (status, hs, body) = join_call(agent, base, &b.stream_id, &b.join_token, "nonce-1");
    assert_eq!(status, 200, "join failed: {:?}", String::from_utf8_lossy(&body));
    assert_eq!(hs.get("cache-control").map(String::as_str), Some("no-store"));
    let v = json_value(&body);
    assert_eq!(v["v"], json!(1));
    assert_eq!(v["stream_id"], json!(b.stream_id));
    assert_eq!(v["role"], json!("subscribe"));
    assert_eq!(v["obs_schema"], json!(2));
    assert_eq!(v["obs_version"], json!(2));
    v["subscribe_token"].as_str().unwrap().to_string()
}

fn obs_json(player: &str, tick: u64, marker: &str) -> String {
    json!({
        "schema": 2,
        "obs_version": 2,
        "mode": "player",
        "player_name": player,
        "player_connected": true,
        "tick": tick,
        "pos": {"x": 1.0, "y": 2.0, "z": 3.0},
        "note": marker,
    })
    .to_string()
}

fn wire_from_raws(stream: &str, session: &str, first_seq: u64, raws: &[String]) -> Vec<u8> {
    let env = build_envelope(stream, session, first_seq, None, raws).unwrap();
    compress_envelope(&env).unwrap()
}

fn single_wire(stream: &str, session: &str, seq: u64, tick: u64, marker: &str) -> Vec<u8> {
    wire_from_raws(stream, session, seq, &[obs_json("bot", tick, marker)])
}

fn publish(
    agent: &ureq::Agent,
    base: &str,
    stream_id: &str,
    token: Option<&str>,
    wire: &[u8],
) -> (u16, HashMap<String, String>, Vec<u8>) {
    post_auth(
        agent,
        &format!("{base}/v1/streams/{stream_id}/batch"),
        token,
        "application/vnd.ferncove.envelope+json",
        wire,
    )
}

fn observe_req(
    agent: &ureq::Agent,
    base: &str,
    stream_id: &str,
    token: Option<&str>,
    query: &str,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let url = format!("{base}/v1/streams/{stream_id}/observations?{query}");
    let mut req = agent.get(&url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    call_parts(req.call())
}

fn decode_batch(body: &[u8]) -> Envelope {
    let json = decompress_response_body(body).unwrap();
    parse_envelope(&json).unwrap()
}

fn wait_for<F: Fn() -> bool>(timeout: Duration, cond: F) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    cond()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn health_listing_and_auth_role_matrix() {
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_logs = logs.clone();
    let sink: LogSink = Arc::new(move |line: &str| sink_logs.lock().unwrap().push(line.to_string()));
    let server = start_in_memory(Some(sink));
    let app = server.app();
    let base = base_of(&server);
    let agent = agent_long();

    // Health: no stream data, no auth, Cache-Control: no-store.
    let (status, hs, body) = call_parts(agent.get(&format!("{base}/v1/health")).call());
    assert_eq!(status, 200);
    assert_eq!(hs.get("cache-control").map(String::as_str), Some("no-store"));
    let hv = json_value(&body);
    assert_eq!(hv["ok"], json!(true));
    assert_eq!(hv["v"], json!(1));
    assert!(hv.get("streams").is_none() && hv.get("stream_id").is_none());
    assert_eq!(
        call_parts(agent.post(&format!("{base}/v1/health")).send_bytes(b"")).0,
        405
    );
    assert_eq!(call_parts(agent.get(&format!("{base}/v1/join")).call()).0, 405);
    assert_eq!(call_parts(agent.get(&format!("{base}/v1/nope")).call()).0, 404);

    // Stream creation metadata never exposes tokens or hashes.
    let b1 = app.create_stream("lab-one", "bot").unwrap();
    let b2 = app.create_stream("lab-two", "bot").unwrap();
    assert_ne!(b1.stream_id, b2.stream_id);
    assert!(b1.stream_id.starts_with("st_"));
    assert!(b1.publish_token.starts_with("mgp_"));
    assert!(b1.join_token.starts_with("mgj_"));
    assert!(app.create_stream("", "bot").is_err());
    assert!(app.create_stream("lab", "").is_err());
    assert!(app.create_stream("lab", "two words").is_err());
    let list = app.list_streams().unwrap();
    assert_eq!(list.len(), 2);
    let lv = serde_json::to_value(&list[0]).unwrap();
    for forbidden in ["publish_token", "join_token", "subscribe_token", "publish_sha256", "join_sha256", "subscribe_sha256"] {
        assert!(lv.get(forbidden).is_none(), "listing must not expose {forbidden}");
    }
    let _ = (b1.label.clone(), b1.player.clone(), b1.join_expires_at, b1.created_at);

    // Join single-use and role checks.
    let sub1 = join_ok(&agent, &base, &b1);
    assert!(sub1.starts_with("mgs_"));
    let (st, _, body) = join_call(&agent, &base, &b1.stream_id, &b1.join_token, "nonce-2");
    assert_eq!(st, 403);
    assert_eq!(error_code(&body), "join_used");

    let stale = app.create_stream_with_ttl("lab-exp", "bot", 0).unwrap();
    let (st, _, body) = join_call(&agent, &base, &stale.stream_id, &stale.join_token, "n");
    assert_eq!(st, 403);
    assert_eq!(error_code(&body), "join_expired");

    // Join with the wrong role token.
    let (st, _, _) = join_call(&agent, &base, &b2.stream_id, &b2.publish_token, "n");
    assert_eq!(st, 401);
    // Join body stream_id must match the token's stream.
    let (st, _, body) = join_call(&agent, &base, &b2.stream_id, &b1.join_token, "n");
    assert_eq!(st, 400);
    assert_eq!(error_code(&body), "stream_mismatch");
    let (st, _, _) = join_call(&agent, &base, &b2.stream_id, &sub1, "n");
    assert_eq!(st, 401);

    // Publish token works only for publishing its own stream.
    let w1 = single_wire(&b1.stream_id, "s1", 1, 1, "one");
    let (st, _, ack) = publish(&agent, &base, &b1.stream_id, Some(&b1.publish_token), &w1);
    assert_eq!(st, 200, "{:?}", json_value(&ack));
    assert_eq!(json_value(&ack)["high_water"], json!(1));
    let (st, _, _) = publish(&agent, &base, &b2.stream_id, Some(&b1.publish_token), &w1);
    assert_eq!(st, 401, "cross-stream publish must fail");
    let (st, _, _) = publish(&agent, &base, "st_unknown", Some(&b1.publish_token), &w1);
    assert_eq!(st, 404);
    let (st, _, _) = publish(&agent, &base, &b1.stream_id, None, &w1);
    assert_eq!(st, 401);
    let (st, _, _) = publish(&agent, &base, &b1.stream_id, Some(&sub1), &w1);
    assert_eq!(st, 401, "subscribe token cannot publish");
    let (st, _, _) = publish(&agent, &base, &b1.stream_id, Some(&b1.join_token), &w1);
    assert_eq!(st, 401, "join token is not a publish token");
    let b_unused = app.create_stream("unused", "bot").unwrap();
    let (st, _, _) = publish(&agent, &base, &b_unused.stream_id, Some(&b_unused.join_token), &w1);
    assert_eq!(st, 401, "unused join token cannot publish");

    // Read role separation.
    let q = "after=0&session=s1&wait_ms=0";
    let (st, _, _) = observe_req(&agent, &base, &b1.stream_id, None, q);
    assert_eq!(st, 401);
    let (st, _, _) = observe_req(&agent, &base, &b1.stream_id, Some(&b1.publish_token), q);
    assert_eq!(st, 401, "publish token cannot read");
    let (st, _, _) = observe_req(&agent, &base, &b1.stream_id, Some(&b1.join_token), q);
    assert_eq!(st, 401, "join token is not a subscribe token");
    let (st, _, _) = observe_req(&agent, &base, &b_unused.stream_id, Some(&b_unused.join_token), q);
    assert_eq!(st, 401, "join token cannot read before it is exchanged");
    let sub2 = join_ok(&agent, &base, &b2);
    let (st, _, _) = observe_req(&agent, &base, &b1.stream_id, Some(&sub2), q);
    assert_eq!(st, 401, "cross-stream subscribe must fail");
    let (st, _, _) = publish(&agent, &base, &b2.stream_id, Some(&sub2), &w1);
    assert_eq!(st, 401);
    let (st, _, _) = observe_req(&agent, &base, &b2.stream_id, Some(&sub2), "after=0&wait_ms=0");
    assert_eq!(st, 200, "empty session returns heartbeat");

    // Revocation rejects all three roles.
    let b3 = app.create_stream("to-revoke", "bot").unwrap();
    let sub3 = join_ok(&agent, &base, &b3);
    assert!(app.revoke_stream(&b3.stream_id).unwrap());
    assert!(!app.revoke_stream("st_missing").unwrap());
    let w3 = single_wire(&b3.stream_id, "s", 1, 1, "x");
    let (st, _, body) = publish(&agent, &base, &b3.stream_id, Some(&b3.publish_token), &w3);
    assert_eq!((st, error_code(&body).as_str()), (403, "revoked"));
    let (st, _, body) = observe_req(&agent, &base, &b3.stream_id, Some(&sub3), "wait_ms=0");
    assert_eq!((st, error_code(&body).as_str()), (403, "revoked"));
    let b4 = app.create_stream("revoked-unused", "bot").unwrap();
    app.revoke_stream(&b4.stream_id).unwrap();
    let (st, _, body) = join_call(&agent, &base, &b4.stream_id, &b4.join_token, "n");
    assert_eq!((st, error_code(&body).as_str()), (403, "revoked"));

    // Request log format: only allowed fields, no secrets.
    let lines = logs.lock().unwrap().clone();
    assert!(!lines.is_empty());
    for line in &lines {
        assert!(line.starts_with("relay method="), "unexpected log line {line:?}");
        for field in ["method=", "status=", "stream_id=", "bytes=", "duration_ms="] {
            assert!(line.contains(field));
        }
        for secret in [&b1.publish_token, &b1.join_token, &sub1, "Bearer", "lab-one"] {
            assert!(!line.contains(secret), "log leaked secret");
        }
    }
}

#[test]
fn replay_overlap_old_session_tombstones_and_invalid_obs() {
    let server = start_in_memory(None);
    let app = server.app();
    let base = base_of(&server);
    let agent = agent_long();
    let b = create(&app);
    let sub = join_ok(&agent, &base, &b);

    // Session s1: seq 1..2 accepted.
    let w12 = wire_from_raws(
        &b.stream_id,
        "s1",
        1,
        &[obs_json("bot", 1, "a"), obs_json("bot", 2, "b")],
    );
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w12);
    assert_eq!(st, 200);
    let v = json_value(&body);
    assert_eq!((v["first_seq"].as_u64(), v["last_seq"].as_u64(), v["high_water"].as_u64()), (Some(1), Some(2), Some(2)));

    // Duplicate, overlap and reordered batches are all 409.
    for (first, ticks) in [
        (1u64, vec![1u64, 2u64]), // duplicate
        (2, vec![2, 3]),         // overlap
        (1, vec![1]),            // old
    ] {
        let raws: Vec<String> = ticks.iter().map(|t| obs_json("bot", *t, "dup")).collect();
        let w = wire_from_raws(&b.stream_id, "s1", first, &raws);
        let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w);
        assert_eq!(st, 409, "first={first}: {:?}", json_value(&body));
        assert_eq!(error_code(&body), "replay_or_out_of_order");
    }
    // Gap within the session is allowed and advances high-water.
    let w4 = single_wire(&b.stream_id, "s1", 4, 4, "gap");
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w4);
    assert_eq!(st, 200);
    assert_eq!(json_value(&body)["high_water"], json!(4));
    // Old batch first_seq 3 <= high_water 4 is rejected even though 3 was lost.
    let w3 = single_wire(&b.stream_id, "s1", 3, 3, "late");
    let (st, _, _) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w3);
    assert_eq!(st, 409);

    // Stream id mismatch inside an otherwise valid envelope.
    let other = create(&app);
    let w_wrong = single_wire(&other.stream_id, "s1", 5, 5, "wrong-stream");
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_wrong);
    assert_eq!(st, 400);
    assert_eq!(error_code(&body), "stream_mismatch");

    // Player mismatch.
    let w_other_player = wire_from_raws(&b.stream_id, "s1", 5, &[obs_json("eve", 5, "e")]);
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_other_player);
    assert_eq!((st, error_code(&body).as_str()), (400, "player_mismatch"));

    // Invalid snapshot (bad view_tick > tick) rejected atomically; high-water stays 4.
    let mut bad_obs: Value = serde_json::from_str(&obs_json("bot", 5, "bad")).unwrap();
    bad_obs["view_tick"] = json!(99);
    let w_bad = compress_envelope(&build_manual_env(
        &b.stream_id,
        "s1",
        5,
        vec![(5, bad_obs.to_string())],
    ))
    .unwrap();
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_bad);
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_obs"));
    let (st, _, _) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=4&session=s1&wait_ms=0");
    assert_eq!(st, 200);
    // Ring still has only the earlier batches (no seq 5).
    let (_, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=2&session=s1&wait_ms=0");
    assert_eq!(hs.get("x-ferncove-encoding").map(String::as_str), Some("deflate"));
    let env = decode_batch(&body);
    assert_eq!((env.first_seq, env.last_seq), (4, 4));

    // Zero first_seq is malformed.
    let mut env0 = build_envelope(&b.stream_id, "s1", 5, None, &[obs_json("bot", 5, "z")]).unwrap();
    env0.first_seq = 0;
    env0.last_seq = 0;
    env0.snapshots[0].seq = 0;
    let w0 = compress_envelope(&env0).unwrap();
    let (st, _, _) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w0);
    assert_eq!(st, 400);

    // Non-contiguous sequence numbers inside a manifold batch.
    let raw1 = obs_json("bot", 5, "n1");
    let raw2 = obs_json("bot", 6, "n2");
    let raw3 = obs_json("bot", 7, "n3");
    let env_nc = Envelope {
        v: 1,
        kind: "batch".into(),
        stream_id: b.stream_id.clone(),
        session_id: "s1".into(),
        obs_schema: 2,
        obs_version: 2,
        first_seq: 5,
        last_seq: 7,
        dropped: None,
        snapshots: vec![
            Snapshot { seq: 5, obs: RawValue::from_string(raw1).unwrap() },
            Snapshot { seq: 6, obs: RawValue::from_string(raw2).unwrap() },
            Snapshot { seq: 8, obs: RawValue::from_string(raw3).unwrap() },
        ],
    };
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &compress_envelope(&env_nc).unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "non_contiguous_sequences"));

    // New session s2 retires s1 and clears the ring.
    let w_s2 = wire_from_raws(
        &b.stream_id,
        "s2",
        1,
        &[obs_json("bot", 10, "s2a"), obs_json("bot", 11, "s2b")],
    );
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_s2);
    assert_eq!(st, 200, "{:?}", json_value(&body));
    assert_eq!(json_value(&body)["high_water"], json!(2));

    // Old cursor/session sees the new session's earliest batch, flagged changed, without old data.
    let (st, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=4&session=s1&wait_ms=0");
    assert_eq!(st, 200);
    assert_eq!(hs.get("x-ferncove-session-changed").map(String::as_str), Some("1"));
    assert!(hs.get("x-ferncove-gap").is_none());
    let env = decode_batch(&body);
    assert_eq!(env.session_id, "s2");
    assert_eq!((env.first_seq, env.last_seq), (1, 2));
    assert!(String::from_utf8_lossy(&decompress_response_body(&body).unwrap()).contains("s2b"));
    assert!(!String::from_utf8_lossy(&decompress_response_body(&body).unwrap()).contains("gap"));

    // Retired session is rejected forever (tombstone).
    let w_old = single_wire(&b.stream_id, "s1", 5, 5, "old-session");
    let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_old);
    assert_eq!((st, error_code(&body).as_str()), (409, "session_retired"));
    // Current session still enforces first_seq > high_water.
    let w_dup_s2 = single_wire(&b.stream_id, "s2", 2, 12, "dup-s2");
    let (st, _, _) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_dup_s2);
    assert_eq!(st, 409);
    let w_s2_3 = single_wire(&b.stream_id, "s2", 3, 12, "s2c");
    let (st, _, _) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w_s2_3);
    assert_eq!(st, 200);
    let (st, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=2&session=s2&wait_ms=0");
    assert_eq!(st, 200);
    assert!(hs.get("x-ferncove-session-changed").is_none());
    assert_eq!(decode_batch(&body).first_seq, 3);
}

#[test]
fn ring_overflow_gap_long_poll_wakeup_and_heartbeat() {
    let server = start_in_memory(None);
    let app = server.app();
    let base = base_of(&server);
    let agent = agent_long();
    let b = create(&app);
    let sub = join_ok(&agent, &base, &b);
    for seq in 1..=10u64 {
        let w = single_wire(&b.stream_id, "s1", seq, seq, &format!("m{seq}"));
        let (st, _, body) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w);
        assert_eq!(st, 200, "seq {seq}: {:?}", json_value(&body));
    }

    // 8-batch ring drops seq 1..2; earliest response reports gap 2.
    let (st, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=0&session=s1&wait_ms=0");
    assert_eq!(st, 200);
    assert_eq!(hs.get("cache-control").map(String::as_str), Some("no-store"));
    assert_eq!(hs.get("content-type").map(String::as_str), Some("application/vnd.ferncove.envelope+json"));
    assert_eq!(hs.get("x-ferncove-encoding").map(String::as_str), Some("deflate"));
    assert_eq!(hs.get("x-ferncove-gap").map(String::as_str), Some("2"));
    assert!(hs.get("x-ferncove-session-changed").is_none());
    let env = decode_batch(&body);
    assert_eq!((env.first_seq, env.last_seq), (3, 3));

    // Cursor exactly on a retained batch: next batch, no gap header.
    let (st, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=3&session=s1&wait_ms=0");
    assert_eq!(st, 200);
    assert!(hs.get("x-ferncove-gap").is_none());
    assert_eq!(decode_batch(&body).first_seq, 4);

    // First poll without session: reset to earliest retained, marked changed + gap.
    let (st, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=0&wait_ms=0");
    assert_eq!(st, 200);
    assert_eq!(hs.get("x-ferncove-gap").map(String::as_str), Some("2"));
    assert_eq!(hs.get("x-ferncove-session-changed").map(String::as_str), Some("1"));
    assert_eq!(decode_batch(&body).first_seq, 3);

    // Heartbeat after wait_ms when no newer batch exists.
    let t0 = Instant::now();
    let (st, hs, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=10&session=s1&wait_ms=120");
    let elapsed = t0.elapsed();
    assert_eq!(st, 200);
    assert!(elapsed >= Duration::from_millis(100), "returned too early: {elapsed:?}");
    assert!(elapsed < Duration::from_secs(3));
    assert_eq!(hs.get("cache-control").map(String::as_str), Some("no-store"));
    assert_eq!(hs.get("content-type").map(String::as_str), Some("application/json"));
    assert!(hs.get("x-ferncove-encoding").is_none());
    let hb = json_value(&body);
    assert_eq!(hb["v"], json!(1));
    assert_eq!(hb["type"], json!("heartbeat"));
    assert_eq!(hb["stream_id"], json!(b.stream_id));
    assert_eq!(hb["session_id"], json!("s1"));
    assert_eq!(hb["high_water"], json!(10));
    assert!(hb["ts"].as_u64().unwrap() > 0);

    // Query validation.
    for (q, expect) in [
        ("after=10&session=s1&wait_ms=20001", "wait_ms_too_large"),
        ("after=10&wait_ms=abc", "bad_wait_ms"),
        ("after=x", "bad_after"),
        ("after=1&token=leak", "unknown_query_param"),
        ("session=bad%2fid", "bad_session"),
    ] {
        let (st, _, body) = observe_req(&agent, &base, &b.stream_id, Some(&sub), q);
        assert_eq!(st, 400, "query {q}");
        assert_eq!(error_code(&body), expect);
    }

    // Long-poll wakes up when a new batch arrives.
    let wake_agent = agent_long();
    let wake_base = base.clone();
    let wake_stream = b.stream_id.clone();
    let wake_sub = sub.clone();
    let handle = thread::spawn(move || {
        let t = Instant::now();
        let r = observe_req(&wake_agent, &wake_base, &wake_stream, Some(&wake_sub), "after=10&session=s1&wait_ms=5000");
        (r, t.elapsed())
    });
    thread::sleep(Duration::from_millis(150));
    let w11 = single_wire(&b.stream_id, "s1", 11, 11, "m11");
    assert_eq!(publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w11).0, 200);
    let ((st, hs, body), wake_elapsed) = handle.join().unwrap();
    assert_eq!(st, 200);
    assert!(wake_elapsed >= Duration::from_millis(100) && wake_elapsed < Duration::from_secs(3));
    assert!(hs.get("x-ferncove-gap").is_none());
    assert_eq!(decode_batch(&body).first_seq, 11);

    // Revocation wakes a long-poll with 403.
    let rev_agent = agent_long();
    let rev_base = base.clone();
    let rev_stream = b.stream_id.clone();
    let rev_sub = sub.clone();
    let handle = thread::spawn(move || {
        observe_req(&rev_agent, &rev_base, &rev_stream, Some(&rev_sub), "after=11&session=s1&wait_ms=5000")
    });
    thread::sleep(Duration::from_millis(150));
    app.revoke_stream(&b.stream_id).unwrap();
    let (st, _, body) = handle.join().unwrap();
    assert_eq!((st, error_code(&body).as_str()), (403, "revoked"));

    // 1 MiB ring byte cap: five ~210 KiB compressed-tiny batches => only last 4 retained.
    let b_big = create(&app);
    let sub_big = join_ok(&agent, &base, &b_big);
    let big_pad: Vec<String> = (0..210).map(|_| format!("\"{}\"", "a".repeat(1000))).collect();
    let big_obs = format!(
        "{{\"schema\":2,\"obs_version\":2,\"mode\":\"player\",\"player_name\":\"bot\",\"player_connected\":true,\"tick\":{},\"pad\":[{}]}}",
        1,
        big_pad.join(",")
    );
    for seq in 1..=5u64 {
        let w = wire_from_raws(&b_big.stream_id, "sb", seq, &[big_obs.clone()]);
        assert!(w.len() < 64 * 1024);
        let (st, _, body) = publish(&agent, &base, &b_big.stream_id, Some(&b_big.publish_token), &w);
        assert_eq!(st, 200, "big seq {seq}: {:?}", json_value(&body));
    }
    let info = app.list_streams().unwrap().into_iter().find(|s| s.stream_id == b_big.stream_id).unwrap();
    assert!(info.ring_batches <= 4, "ring_batches={}", info.ring_batches);
    assert!(info.ring_bytes <= 1024 * 1024, "ring_bytes={}", info.ring_bytes);
    assert!(info.dropped_batches >= 1);
    let (st, hs, body) = observe_req(&agent, &base, &b_big.stream_id, Some(&sub_big), "after=0&session=sb&wait_ms=0");
    assert_eq!(st, 200);
    let env = decode_batch(&body);
    assert_eq!(env.first_seq, 2, "byte cap must drop the oldest batch");
    assert_eq!(hs.get("x-ferncove-gap").map(String::as_str), Some("1"));
}

#[test]
fn size_caps_deep_json_huge_strings_and_malformed_requests() {
    let server = start_in_memory(None);
    let app = server.app();
    let base = base_of(&server);
    let agent = agent_long();
    let b = create(&app);
    let pub_token = b.publish_token.clone();
    let post = |body: &[u8]| publish(&agent, &base, &b.stream_id, Some(&pub_token), body);

    // Decompression bomb: valid JSON padded with whitespace well over 256 KiB,
    // compressed under 64 KiB.
    let env = build_envelope(&b.stream_id, "s1", 1, None, &[obs_json("bot", 1, "pad")]).unwrap();
    let mut padded = serialize_envelope(&env).unwrap();
    padded.extend(std::iter::repeat(b' ').take(300 * 1024));
    let bomb = zlib_compress(&padded).unwrap();
    assert!(bomb.len() < 64 * 1024);
    let (st, _, body) = post(&bomb);
    assert_eq!(st, 413, "{:?}", json_value(&body));
    assert_eq!(error_code(&body), "envelope_too_large");

    // Compressed request body over 64 KiB rejected at the HTTP layer.
    let (st, _, body) = post(&vec![0u8; 64 * 1024 + 1]);
    assert_eq!(st, 413);
    assert_eq!(error_code(&body), "body_too_large");
    let big_json = vec![b'x'; 70 * 1024];
    let (st, _, _) = post(&big_json);
    assert_eq!(st, 413);

    // Malformed deflate and malformed JSON inside zlib.
    let (st, _, body) = post(b"definitely not zlib");
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_deflate"));
    let (st, _, body) = post(&zlib_compress(b"{not json").unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_envelope"));

    // Deep JSON inside an otherwise valid envelope/obs.
    let deep = format!("{}1{}", "[".repeat(40), "]".repeat(40));
    let deep_obs = format!(
        "{{\"schema\":2,\"obs_version\":2,\"mode\":\"player\",\"player_name\":\"bot\",\"player_connected\":false,\"tick\":1,\"extra\":{deep}}}"
    );
    let deep_env = build_manual_env(&b.stream_id, "s1", 1, vec![(1, deep_obs)]);
    let (st, _, body) = post(&compress_envelope(&deep_env).unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_obs"));

    // Huge string (>1024 bytes) and huge array (>8192 items).
    let huge_str = "x".repeat(2000);
    let huge_string_obs = format!(
        "{{\"schema\":2,\"obs_version\":2,\"mode\":\"player\",\"player_name\":\"bot\",\"player_connected\":false,\"tick\":1,\"extra\":\"{huge_str}\"}}"
    );
    let env = build_manual_env(&b.stream_id, "s1", 1, vec![(1, huge_string_obs)]);
    let (st, _, body) = post(&compress_envelope(&env).unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_obs"));

    let huge_array: Vec<String> = (0..8200).map(|_| "0".to_string()).collect();
    let huge_array_obs = format!(
        "{{\"schema\":2,\"obs_version\":2,\"mode\":\"player\",\"player_name\":\"bot\",\"player_connected\":false,\"tick\":1,\"extra\":[{}]}}",
        huge_array.join(",")
    );
    let env = build_manual_env(&b.stream_id, "s1", 1, vec![(1, huge_array_obs)]);
    let (st, _, body) = post(&compress_envelope(&env).unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_obs"));

    // 9 snapshots exceed the batch limit.
    let raws: Vec<String> = (1..=9).map(|i| obs_json("bot", i, "n")).collect();
    let env9 = build_manual_env(&b.stream_id, "s1", 1, raws.into_iter().enumerate().map(|(i, r)| (i as u64 + 1, r)).collect());
    let (st, _, body) = post(&compress_envelope(&env9).unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_envelope"));

    // Bad RLE view rejected as invalid_obs.
    let mut bad_view_obs: Value = serde_json::from_str(&obs_json("bot", 4, "v")).unwrap();
    bad_view_obs["view"] = json!({
        "tick": 4, "encoding": "rle2_v1", "cells": 4, "dim": [2, 2],
        "fov": [120.0, 90.0], "range": 64.0, "center": [1, 1],
        "id_runs": [3, 1], "dist_runs": [4, 4], "entities": [], "ms": 1.0
    });
    let env = build_manual_env(&b.stream_id, "s1", 1, vec![(1, bad_view_obs.to_string())]);
    let (st, _, body) = post(&compress_envelope(&env).unwrap());
    assert_eq!((st, error_code(&body).as_str()), (400, "invalid_obs"));

    // None of the rejected requests advanced high-water or stored anything.
    let list = app.list_streams().unwrap();
    let info = list.iter().find(|s| s.stream_id == b.stream_id).unwrap();
    assert_eq!(info.high_water, 0);
    assert_eq!(info.accepted_batches, 0);

    // Raw malformed HTTP: header cap, transfer-encoding, path/method handling.
    let addr = server.addr();
    let raw = |req: &str| -> (u16, String) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let status = out
            .lines()
            .next()
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, out)
    };
    let huge_header = format!(
        "GET /v1/health HTTP/1.1\r\nHost: x\r\nX-Big: {}\r\n\r\n",
        "a".repeat(17 * 1024)
    );
    let (st, out) = raw(&huge_header);
    assert_eq!(st, 431, "{out}");
    let (st, _) = raw("POST /v1/join HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n");
    assert_eq!(st, 400);
    let (st, _) = raw("PUT /v1/health HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(st, 405);
    let (st, _) = raw("GET /v1/streams/st_x/batch HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(st, 405);
    let (st, _) = raw("POST /v1/streams/st_x/observations HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n");
    assert_eq!(st, 405);
    let (st, _) = raw("GET /v1/streams/st_x/nope HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(st, 404);

    // Server is still healthy after all malformed input.
    let (st, _, _) = call_parts(agent.get(&format!("{base}/v1/health")).call());
    assert_eq!(st, 200);
}

fn build_manual_env(stream: &str, session: &str, first: u64, raws: Vec<(u64, String)>) -> Envelope {
    let last = raws.iter().map(|(seq, _)| *seq).max().unwrap_or(first);
    Envelope {
        v: 1,
        kind: "batch".into(),
        stream_id: stream.into(),
        session_id: session.into(),
        obs_schema: 2,
        obs_version: 2,
        first_seq: first,
        last_seq: last,
        dropped: None,
        snapshots: raws
            .into_iter()
            .map(|(seq, raw)| Snapshot { seq, obs: RawValue::from_string(raw).unwrap() })
            .collect(),
    }
}

#[test]
fn state_file_hygiene_logs_and_restart_persistence() {
    let dir = temp_dir("persist");
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_logs = logs.clone();
    let sink: LogSink = Arc::new(move |line: &str| sink_logs.lock().unwrap().push(line.to_string()));
    let server = start_persistent(dir.clone(), Some(sink));
    let app = server.app();
    let base = base_of(&server);
    let agent = agent_long();

    let b = app.create_stream("LABEL_MARK_1", "player_mark").unwrap();
    let sub = join_ok(&agent, &base, &b);
    let marker = "OBS_SECRET_MARK_42";
    let raw = obs_json("player_mark", 7, marker);
    let w = wire_from_raws(&b.stream_id, "sess-persist-1", 1, &[raw]);
    // Envelope for the configured player (obs_json above uses player_mark).
    let (st, _, _) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w);
    assert_eq!(st, 200);
    // Second session retires the first (tombstone must persist).
    let raw2 = obs_json("player_mark", 8, marker);
    let w2 = wire_from_raws(&b.stream_id, "sess-persist-2", 1, &[raw2]);
    let (st, _, _) = publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w2);
    assert_eq!(st, 200);
    let (st, _, _) = observe_req(&agent, &base, &b.stream_id, Some(&sub), "after=0&session=sess-persist-2&wait_ms=0");
    assert_eq!(st, 200);

    let state_text = fs::read_to_string(dir.join("state.json")).unwrap();
    for secret in [&b.publish_token, &b.join_token, &sub, marker, "OBS_SECRET", "\"player_connected\"", "\"pos\""] {
        assert!(!state_text.contains(secret), "state.json leaked {secret:?}");
    }
    assert!(state_text.contains(&hash_token(&b.publish_token)));
    assert!(state_text.contains(&hash_token(&b.join_token)));
    assert!(state_text.contains(&hash_token(&sub)));
    assert!(state_text.contains("sess-persist-2"));
    assert!(state_text.contains("sess-persist-1"), "retired session tombstone persisted");
    // Only state.json in the directory (no temp leftovers).
    let names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, vec!["state.json".to_string()]);

    let lines = logs.lock().unwrap().clone();
    assert!(!lines.is_empty());
    for line in &lines {
        for secret in [&b.publish_token, &b.join_token, &sub, marker, "player_mark", "LABEL_MARK_1"] {
            assert!(!line.contains(secret), "request log leaked {secret:?}: {line}");
        }
        assert!(line.starts_with("relay method="));
    }
    assert!(lines.iter().any(|line| line.contains(&b.stream_id)));

    // Restart on the same state directory.
    server.stop();
    let server2 = start_persistent(dir.clone(), None);
    let app2 = server2.app();
    let base2 = base_of(&server2);
    // Credentials are hashed; publish token still works, join replay still blocked.
    let (st, _, body) = join_call(&agent, &base2, &b.stream_id, &b.join_token, "n2");
    assert_eq!((st, error_code(&body).as_str()), (403, "join_used"));
    // Retired session rejected after restart.
    let w_old = wire_from_raws(&b.stream_id, "sess-persist-1", 2, &[obs_json("player_mark", 9, "old")]);
    let (st, _, body) = publish(&agent, &base2, &b.stream_id, Some(&b.publish_token), &w_old);
    assert_eq!((st, error_code(&body).as_str()), (409, "session_retired"));
    // Ring memory is empty after restart: at the persisted high-water (1) a
    // poll waits zero ms and returns a heartbeat carrying the persisted state.
    let (st, hs, body) = observe_req(&agent, &base2, &b.stream_id, Some(&sub), "after=1&session=sess-persist-2&wait_ms=0");
    assert_eq!(st, 200);
    assert_eq!(hs.get("content-type").map(String::as_str), Some("application/json"));
    let hb = json_value(&body);
    assert_eq!(hb["type"], json!("heartbeat"));
    assert_eq!(hb["high_water"], json!(1));
    // Current session continues at seq 2; a cursor at 0 then sees only the
    // retained seq 2, with a gap of 1 (history was lost across restart).
    let w_cur = wire_from_raws(&b.stream_id, "sess-persist-2", 2, &[obs_json("player_mark", 9, "cur")]);
    let (st, _, _) = publish(&agent, &base2, &b.stream_id, Some(&b.publish_token), &w_cur);
    assert_eq!(st, 200);
    let (st, hs, body) = observe_req(&agent, &base2, &b.stream_id, Some(&sub), "after=0&session=sess-persist-2&wait_ms=0");
    assert_eq!(st, 200);
    assert_eq!(hs.get("x-ferncove-gap").map(String::as_str), Some("1"));
    assert_eq!(decode_batch(&body).first_seq, 2);
    assert_eq!(app2.list_streams().unwrap()[0].high_water, 2);
    let _ = app2.revoke_stream(&b.stream_id);
    server2.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn observer_mirrors_raw_obs_handles_stale_session_change_and_relay_loss() {
    let server = start_in_memory(None);
    let app = server.app();
    let base = base_of(&server);
    let agent = agent_long();
    let b = app.create_stream("lab", "bot").unwrap();
    let _ = &b.label;

    let cred_path = temp_file("cred");
    let creds = join_and_save(&base, &b.stream_id, &b.join_token, "test-agent", "nonce-obs", &cred_path).unwrap();
    let loaded = load_credentials(&cred_path, &b.stream_id).unwrap();
    assert_eq!(loaded.subscribe_token, creds.subscribe_token);
    assert_eq!(creds.stream_id, b.stream_id);
    // Credentials file has the token, state files must never contain it.
    let state_out = temp_file("state");
    let _ = fs::remove_file(&state_out);

    // Handcrafted raw obs with unusual key order, spacing and unicode escapes.
    let raw1 = "{\"schema\":2, \"obs_version\":2, \"mode\":\"player\", \"player_name\":\"bot\", \"player_connected\":true, \"tick\":21, \"pos\":{\"x\":1.0,\"y\":2.0,\"z\":3.0}, \"note\":\"caf\\u00e9 RAW_ONE\"}".to_string();
    let raw2 = obs_json("bot", 22, "RAW_TWO");
    let raw3 = obs_json("bot", 23, "RAW_THREE");

    // --once mirror of exact raw bytes.
    let w1 = wire_from_raws(&b.stream_id, "obs-s1", 1, &[raw1.clone()]);
    assert_eq!(publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w1).0, 200);
    let cfg = ObserverConfig {
        relay: base.clone(),
        stream_id: b.stream_id.clone(),
        subscribe_token: loaded.subscribe_token.clone(),
        state_out: state_out.clone(),
        wait_ms: 0,
        stale_ms: 500,
        once: true,
    };
    let mut once_obs = Observer::new(cfg).unwrap();
    assert_eq!(once_obs.run_once().unwrap(), OnceOutcome::Mirrored);
    assert_eq!(fs::read(&state_out).unwrap(), raw1.as_bytes(), "raw obs JSON preserved verbatim");
    let state_text = fs::read_to_string(&state_out).unwrap();
    assert!(!state_text.contains(&creds.subscribe_token) && !state_text.contains(&base));

    // Continuous observer on same stream: cursor is 0 again, so it replays seq 1
    // then tracks seq 2, session change and staleness.
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let cred_token = loaded.subscribe_token.clone();
    let obs_cfg = ObserverConfig {
        relay: base.clone(),
        stream_id: b.stream_id.clone(),
        subscribe_token: cred_token,
        state_out: state_out.clone(),
        wait_ms: 50,
        stale_ms: 250,
        once: false,
    };
    let mut observer = Observer::new(obs_cfg).unwrap();
    let handle = thread::spawn(move || observer.run(&stop_thread));
    assert!(wait_for(Duration::from_secs(3), || {
        fs::read(&state_out).map(|b| b == raw1.as_bytes()).unwrap_or(false)
    }), "initial mirror not written");

    // Publish seq 2 in the same session -> mirrored raw.
    let w2 = wire_from_raws(&b.stream_id, "obs-s1", 2, &[raw2.clone()]);
    assert_eq!(publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w2).0, 200);
    assert!(wait_for(Duration::from_secs(3), || {
        fs::read(&state_out).map(|b| b == raw2.as_bytes()).unwrap_or(false)
    }), "second mirror not written");

    // No new observations for > stale_ms -> minimal disconnected state.
    assert!(wait_for(Duration::from_secs(3), || {
        let v: Value = fs::read(&state_out).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        v["player_connected"] == json!(false) && v["schema"] == json!(2) && v["obs_version"] == json!(2) && v["mode"] == json!("player")
    }), "stale mirror not written");
    let stale_text = fs::read_to_string(&state_out).unwrap();
    assert!(!stale_text.contains(&creds.subscribe_token) && !stale_text.contains(&base));
    assert!(serde_json::from_str::<Value>(&stale_text).unwrap().get("relay").is_none());

    // New valid batch after stale recovers.
    let w3 = wire_from_raws(&b.stream_id, "obs-s1", 3, &[raw3.clone()]);
    assert_eq!(publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w3).0, 200);
    assert!(wait_for(Duration::from_secs(3), || {
        fs::read(&state_out).map(|b| b == raw3.as_bytes()).unwrap_or(false)
    }), "recovery mirror not written");

    // New session resets the cursor and mirrors its first batch.
    let raw4 = obs_json("bot", 24, "RAW_FOUR_NEW_SESSION");
    let w4 = wire_from_raws(&b.stream_id, "obs-s2", 1, &[raw4.clone()]);
    assert_eq!(publish(&agent, &base, &b.stream_id, Some(&b.publish_token), &w4).0, 200);
    assert!(wait_for(Duration::from_secs(3), || {
        fs::read(&state_out).map(|b| b == raw4.as_bytes()).unwrap_or(false)
    }), "new-session mirror not written");

    // Relay loss -> stale disconnected state.
    server.stop();
    assert!(wait_for(Duration::from_secs(4), || {
        let v: Value = fs::read(&state_out).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        v["player_connected"] == json!(false)
    }), "relay loss did not produce disconnected state");

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap().unwrap();
    let _ = fs::remove_file(&cred_path);
    let _ = fs::remove_file(&state_out);
}

fn fake_relay_once(body: Vec<u8>, encoding: Option<&'static str>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            let n = sock.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            req.extend_from_slice(&buf[..n]);
            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let mut head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.ferncove.envelope+json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
            body.len()
        );
        if let Some(enc) = encoding {
            head.push_str(&format!("X-Ferncove-Encoding: {enc}\r\n"));
        }
        head.push_str("\r\n");
        let _ = sock.write_all(head.as_bytes());
        let _ = sock.write_all(&body);
        let _ = sock.flush();
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn observer_writes_disconnected_on_invalid_payload_and_caps() {
    let token = format!("mgs_{}", "a".repeat(43));
    let stream = "st_fake";
    // Invalid PlayerState inside a structurally valid, validly compressed envelope.
    let mut bad_obs: Value = serde_json::from_str(&obs_json("bot", 5, "bad")).unwrap();
    bad_obs["view_tick"] = json!(999);
    let raw = bad_obs.to_string();
    let env = build_manual_env(stream, "s1", 1, vec![(1, raw)]);
    let wire = zlib_compress(&serde_json::to_vec(&env).unwrap()).unwrap();
    let state_out = temp_file("fake_state");
    // Pre-seed a bogus "connected" file so we prove it is replaced.
    fs::write(&state_out, br#"{"schema":2,"obs_version":2,"mode":"player","player_name":"bot","player_connected":true,"tick":1}"#).unwrap();
    let (base, handle) = fake_relay_once(wire, Some("deflate"));
    let mut obs = Observer::new(ObserverConfig {
        relay: base,
        stream_id: stream.into(),
        subscribe_token: token.clone(),
        state_out: state_out.clone(),
        wait_ms: 0,
        stale_ms: 500,
        once: true,
    })
    .unwrap();
    let outcome = obs.run_once().unwrap();
    assert!(matches!(outcome, OnceOutcome::Disconnected(_)));
    handle.join().unwrap();
    let text = fs::read_to_string(&state_out).unwrap();
    let v = json_value(text.as_bytes());
    assert_eq!(v["schema"], json!(2));
    assert_eq!(v["obs_version"], json!(2));
    assert_eq!(v["mode"], json!("player"));
    assert_eq!(v["player_connected"], json!(false));
    assert!(!text.contains(&token));

    // Decompression bomb response (>256 KiB decompressed) -> disconnected.
    let mut padded = serde_json::to_vec(&env).unwrap();
    padded.extend(std::iter::repeat(b' ').take(300 * 1024));
    let bomb = zlib_compress(&padded).unwrap();
    let (base, handle) = fake_relay_once(bomb, Some("deflate"));
    let mut obs = Observer::new(ObserverConfig {
        relay: base,
        stream_id: stream.into(),
        subscribe_token: token.clone(),
        state_out: state_out.clone(),
        wait_ms: 0,
        stale_ms: 500,
        once: true,
    })
    .unwrap();
    assert!(matches!(obs.run_once().unwrap(), OnceOutcome::Disconnected(_)));
    handle.join().unwrap();
    let v: Value = serde_json::from_slice(&fs::read(&state_out).unwrap()).unwrap();
    assert_eq!(v["player_connected"], json!(false));

    // Wrong stream id inside a valid envelope -> disconnected.
    let good_env = build_envelope("st_other", "s1", 1, None, &[obs_json("bot", 1, "x")]).unwrap();
    let (base, handle) = fake_relay_once(zlib_compress(&serde_json::to_vec(&good_env).unwrap()).unwrap(), Some("deflate"));
    let mut obs = Observer::new(ObserverConfig {
        relay: base,
        stream_id: stream.into(),
        subscribe_token: token,
        state_out: state_out.clone(),
        wait_ms: 0,
        stale_ms: 500,
        once: true,
    })
    .unwrap();
    assert!(matches!(obs.run_once().unwrap(), OnceOutcome::Disconnected(_)));
    handle.join().unwrap();
    let _ = fs::remove_file(&state_out);
}

#[test]
fn delayed_request_after_accept_is_served() {
    let server = start_in_memory(None);
    let addr = server.addr();
    for i in 0..3 {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        // The connection is accepted while the client is still quiet; the
        // handler must stay blocking and wait for the request bytes.
        thread::sleep(Duration::from_millis(25));
        s.write_all(b"GET /v1/health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .unwrap();
        s.flush().unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out)
            .unwrap_or_else(|e| panic!("iter {i}: {e}"));
        assert!(out.starts_with("HTTP/1.1 200"), "iter {i}: {out:?}");
        assert!(out.contains("\"service\":\"ferncove-relay\""), "iter {i}: {out:?}");
    }
}

#[test]
fn out_of_process_stream_admin_changes_are_visible_through_http() {
    let dir = temp_dir("admin_refresh");
    let admin = AppState::open(Some(dir.clone())).unwrap();
    let b1 = admin.create_stream("lab-a", "bot").unwrap();
    let server = start_persistent(dir.clone(), Some(Arc::new(|_| {})));
    let base = base_of(&server);
    let agent = agent_long();

    let sub1 = join_ok(&agent, &base, &b1);
    let (st, _, body) = publish(
        &agent,
        &base,
        &b1.stream_id,
        Some(&b1.publish_token),
        &single_wire(&b1.stream_id, "s1", 1, 1, "a"),
    );
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));

    // Stream created by a separate admin AppState while the server runs.
    let b2 = admin.create_stream("lab-b", "bot").unwrap();
    let _sub2 = join_ok(&agent, &base, &b2);
    let wire2 = single_wire(&b2.stream_id, "s2", 1, 1, "b");
    let (st, _, body) = publish(&agent, &base, &b2.stream_id, Some(&b2.publish_token), &wire2);
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));

    // Out-of-process revocation is picked up by the running server.
    assert!(admin.revoke_stream(&b1.stream_id).unwrap());
    let (st, _, body) = publish(
        &agent,
        &base,
        &b1.stream_id,
        Some(&b1.publish_token),
        &single_wire(&b1.stream_id, "s1", 2, 2, "late"),
    );
    assert_eq!((st, error_code(&body).as_str()), (403, "revoked"));
    let (st, _, body) = observe_req(
        &agent,
        &base,
        &b1.stream_id,
        Some(&sub1),
        "after=1&session=s1&wait_ms=0",
    );
    assert_eq!((st, error_code(&body).as_str()), (403, "revoked"));

    // A later publish to b2 must not resurrect the revoked b1 on disk.
    let wire2b = single_wire(&b2.stream_id, "s2", 2, 2, "b2");
    let (st, _, body) = publish(&agent, &base, &b2.stream_id, Some(&b2.publish_token), &wire2b);
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));
    let disk: Value = serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(disk["streams"][&b1.stream_id]["revoked"], json!(true));
    assert_eq!(
        disk["streams"][&b2.stream_id]["current_session"]["high_water"],
        json!(2)
    );

    server.stop();
    drop(admin);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn join_and_save_refuses_redirects_without_forwarding_token() {
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let target_addr = target.local_addr().unwrap();
    let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirect_addr = redirect.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut sock, _) = redirect.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf);
        let loc = format!("http://{target_addr}/v1/join");
        let resp = format!(
            "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = sock.write_all(resp.as_bytes());
        let _ = sock.flush();
    });
    let token = random_token("mgj_").unwrap();
    let stream = ferncove_relay::auth::random_stream_id().unwrap();
    let cred = temp_file("redirect_cred");
    let err = join_and_save(
        &format!("http://{redirect_addr}"),
        &stream,
        &token,
        "agent-1",
        "nonce-1",
        &cred,
    )
    .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("302") || msg.to_ascii_lowercase().contains("redirect"),
        "unexpected error: {msg}"
    );
    handle.join().unwrap();
    thread::sleep(Duration::from_millis(100));
    match target.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        Ok((mut s, _)) => {
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            panic!(
                "redirect was followed; forwarded request: {}",
                String::from_utf8_lossy(&buf[..n])
            );
        }
        Err(e) => panic!("target accept error: {e}"),
    }
    assert!(!cred.exists());
}

#[test]
fn cli_observe_rejects_unsafe_polling_configs() {
    let exe = env!("CARGO_BIN_EXE_ferncove-relay");
    let missing_cred = temp_file("no_cred");
    let state_out = temp_file("no_state");
    let run = |extra: &[&str]| -> std::process::Output {
        let mut cmd = std::process::Command::new(exe);
        cmd.args([
            "observe",
            "--relay",
            "http://127.0.0.1:9",
            "--stream-id",
            "st_00000000000000000000000000000000",
            "--cred",
            missing_cred.to_str().unwrap(),
            "--state-out",
            state_out.to_str().unwrap(),
        ]);
        cmd.args(extra);
        cmd.output().unwrap()
    };

    let out = run(&["--stale-ms", "0"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--stale-ms must be > 0"), "stderr={err}");

    let out = run(&["--stale-ms", "1000", "--wait-ms", "0"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--wait-ms must be > 0 unless --once is used"),
        "stderr={err}"
    );

    // --once --wait-ms 0 passes flag validation and proceeds to cred load.
    let out = run(&["--stale-ms", "1000", "--wait-ms", "0", "--once"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("--wait-ms must be > 0"), "stderr={err}");
    assert!(err.contains("cred"), "stderr={err}");
}

#[test]
fn random_tokens_are_long_enough() {
    let p = random_token("mgp_").unwrap();
    let j = random_token("mgj_").unwrap();
    assert!(p.starts_with("mgp_") && p.len() >= 47);
    assert!(j.starts_with("mgj_") && j.len() >= 47);
    let _ = Path::new(".");
}
