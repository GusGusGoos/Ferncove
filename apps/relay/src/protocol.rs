//! Wire protocol v1: zlib-wrapped JSON envelope batches, heartbeats, join
//! payloads and the compression/size caps shared by server, client and tests.

use crate::auth::{valid_session_id, valid_stream_id};
use crate::validate::{validate_player_state_str, validate_player_state_str_meta};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::fmt;
use std::io::{Read, Write};

pub const PROTOCOL_VERSION: u32 = 1;
pub const ENVELOPE_TYPE: &str = "batch";
pub const HEARTBEAT_TYPE: &str = "heartbeat";
pub const OBS_SCHEMA: u32 = 2;
pub const OBS_VERSION: u32 = 2;

/// Maximum compressed request body accepted by `POST /batch`.
pub const MAX_COMPRESSED_BYTES: usize = 64 * 1024;
/// Maximum decompressed envelope JSON size.
pub const MAX_ENVELOPE_BYTES: usize = 256 * 1024;
/// Client-side cap for compressed observation responses.  The relay retains
/// the compressed request bytes (<=64 KiB, already validated to decompress to
/// <=256 KiB) and serves them without recompression; this remains a defensive
/// upper bound for any legal response.
pub const MAX_RESPONSE_COMPRESSED_BYTES: usize = MAX_ENVELOPE_BYTES + 64 * 1024;
pub const MAX_SNAPSHOTS: usize = 8;
pub const MAX_WAIT_MS: u64 = 20_000;
pub const DEFAULT_WAIT_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolError(pub &'static str);

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ProtocolError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub seq: u64,
    /// Raw JSON text of the schema-2 PlayerState, kept verbatim so the client
    /// can mirror it without re-serializing or altering fields.
    pub obs: Box<RawValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub v: u32,
    #[serde(rename = "type")]
    pub kind: String,
    pub stream_id: String,
    pub session_id: String,
    pub obs_schema: u32,
    pub obs_version: u32,
    pub first_seq: u64,
    pub last_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<u64>,
    pub snapshots: Vec<Snapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    pub v: u32,
    pub stream_id: String,
    pub agent_id: String,
    pub client_nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinResponse {
    pub v: u32,
    pub stream_id: String,
    pub subscribe_token: String,
    pub role: String,
    pub obs_schema: u32,
    pub obs_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
    pub v: u32,
    #[serde(rename = "type")]
    pub kind: String,
    pub stream_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    pub high_water: u64,
    pub ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchAck {
    pub ok: bool,
    pub v: u32,
    pub stream_id: String,
    pub session_id: String,
    pub first_seq: u64,
    pub last_seq: u64,
    pub high_water: u64,
}

/// zlib-wrap deflate at level 6 (compatible with Luanti's
/// `core.compress(data, "deflate", 6)`).
pub fn zlib_compress(input: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::new(6));
    enc.write_all(input).map_err(|_| ProtocolError("compress_failed"))?;
    enc.finish().map_err(|_| ProtocolError("compress_failed"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecompressError {
    Invalid,
    TooLarge,
}

/// Decompress a zlib-wrapped deflate stream, never producing more than
/// `max_out` bytes (reads at most `max_out + 1` bytes from the decoder, so a
/// compression bomb cannot allocate without bound).
pub fn zlib_decompress_limited(
    input: &[u8],
    max_out: usize,
) -> Result<Vec<u8>, DecompressError> {
    let mut dec = ZlibDecoder::new(input).take((max_out as u64) + 1);
    let mut out = Vec::new();
    // Reserve a modest amount; the `take` wrapper bounds actual growth.
    out.reserve(max_out.min(4096));
    dec.read_to_end(&mut out).map_err(|_| DecompressError::Invalid)?;
    if out.len() > max_out {
        return Err(DecompressError::TooLarge);
    }
    Ok(out)
}

/// Decompress a publish request body: compressed size <=64 KiB, decompressed
/// size <=256 KiB.
pub fn decompress_publish_body(input: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if input.len() > MAX_COMPRESSED_BYTES {
        return Err(ProtocolError("compressed_too_large"));
    }
    match zlib_decompress_limited(input, MAX_ENVELOPE_BYTES) {
        Ok(v) => Ok(v),
        Err(DecompressError::Invalid) => Err(ProtocolError("invalid_deflate")),
        Err(DecompressError::TooLarge) => Err(ProtocolError("envelope_too_large")),
    }
}

/// Decompress an observation response body from the relay.
pub fn decompress_response_body(input: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if input.len() > MAX_RESPONSE_COMPRESSED_BYTES {
        return Err(ProtocolError("response_too_large"));
    }
    match zlib_decompress_limited(input, MAX_ENVELOPE_BYTES) {
        Ok(v) => Ok(v),
        Err(DecompressError::Invalid) => Err(ProtocolError("invalid_deflate")),
        Err(DecompressError::TooLarge) => Err(ProtocolError("envelope_too_large")),
    }
}

pub fn serialize_envelope(env: &Envelope) -> Result<Vec<u8>, ProtocolError> {
    let bytes = serde_json::to_vec(env).map_err(|_| ProtocolError("serialize_failed"))?;
    if bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(ProtocolError("envelope_too_large"));
    }
    Ok(bytes)
}

/// Serialize + compress an envelope for `POST /batch`, enforcing both caps.
pub fn compress_envelope(env: &Envelope) -> Result<Vec<u8>, ProtocolError> {
    let json = serialize_envelope(env)?;
    let out = zlib_compress(&json)?;
    if out.len() > MAX_COMPRESSED_BYTES {
        return Err(ProtocolError("compressed_too_large"));
    }
    Ok(out)
}

/// Compress already-serialized, previously validated envelope JSON for an
/// observation response.
pub fn compress_retained_envelope(json: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if json.len() > MAX_ENVELOPE_BYTES {
        return Err(ProtocolError("envelope_too_large"));
    }
    let out = zlib_compress(json)?;
    if out.len() > MAX_RESPONSE_COMPRESSED_BYTES {
        return Err(ProtocolError("response_too_large"));
    }
    Ok(out)
}

/// Parse an envelope from decompressed JSON bytes.  Structural validation and
/// per-snapshot PlayerState validation are in `validate_envelope`.
pub fn parse_envelope(bytes: &[u8]) -> Result<Envelope, ProtocolError> {
    if bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(ProtocolError("envelope_too_large"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ProtocolError("invalid_json"))?;
    serde_json::from_str::<Envelope>(text).map_err(|_| ProtocolError("invalid_envelope"))
}

fn validate_envelope_header(env: &Envelope, expected_stream: &str) -> Result<(), ProtocolError> {
    if env.v != PROTOCOL_VERSION || env.kind != ENVELOPE_TYPE {
        return Err(ProtocolError("invalid_envelope"));
    }
    if env.obs_schema != OBS_SCHEMA || env.obs_version != OBS_VERSION {
        return Err(ProtocolError("invalid_envelope"));
    }
    if !valid_stream_id(&env.stream_id) || env.stream_id != expected_stream {
        return Err(ProtocolError("stream_mismatch"));
    }
    if !valid_session_id(&env.session_id) {
        return Err(ProtocolError("invalid_envelope"));
    }
    let n = env.snapshots.len();
    if n == 0 || n > MAX_SNAPSHOTS {
        return Err(ProtocolError("invalid_envelope"));
    }
    if env.first_seq == 0 || env.last_seq < env.first_seq {
        return Err(ProtocolError("invalid_envelope"));
    }
    let span = env
        .last_seq
        .checked_sub(env.first_seq)
        .and_then(|d| d.checked_add(1))
        .ok_or(ProtocolError("invalid_envelope"))?;
    if span != n as u64 {
        return Err(ProtocolError("invalid_envelope"));
    }
    Ok(())
}

fn snapshot_want_seq(env: &Envelope, i: usize, snap: &Snapshot) -> Result<(), ProtocolError> {
    let want = env
        .first_seq
        .checked_add(i as u64)
        .ok_or(ProtocolError("invalid_envelope"))?;
    if snap.seq != want {
        return Err(ProtocolError("non_contiguous_sequences"));
    }
    Ok(())
}

/// Full untrusted validation of a decoded envelope:
/// - protocol version / type / schema versions,
/// - stream-scoped identifier match,
/// - 1..=8 snapshots with contiguous sequence numbers,
/// - every snapshot's raw `obs` passes the untrusted schema-2 PlayerState
///   validator.
pub fn validate_envelope(env: &Envelope, expected_stream: &str) -> Result<(), ProtocolError> {
    validate_envelope_header(env, expected_stream)?;
    for (i, snap) in env.snapshots.iter().enumerate() {
        snapshot_want_seq(env, i, snap)?;
        validate_player_state_str(snap.obs.get()).map_err(|_| ProtocolError("invalid_obs"))?;
    }
    Ok(())
}

/// Validate an envelope and enforce that every snapshot belongs to
/// `expected_player`.  Each snapshot's `obs` is parsed only once; malformed
/// snapshots are reported as `invalid_obs` before any `player_mismatch`.
pub fn validate_envelope_for_player(
    env: &Envelope,
    expected_stream: &str,
    expected_player: &str,
) -> Result<(), ProtocolError> {
    validate_envelope_header(env, expected_stream)?;
    let mut mismatch = false;
    for (i, snap) in env.snapshots.iter().enumerate() {
        snapshot_want_seq(env, i, snap)?;
        let (name, _) = validate_player_state_str_meta(snap.obs.get())
            .map_err(|_| ProtocolError("invalid_obs"))?;
        if name != expected_player {
            mismatch = true;
        }
    }
    if mismatch {
        return Err(ProtocolError("player_mismatch"));
    }
    Ok(())
}

/// Validate an envelope and return the latest snapshot's `(player_name, tick)`
/// from the same parse used for validation.
pub fn validate_envelope_with_meta(
    env: &Envelope,
    expected_stream: &str,
) -> Result<(String, u64), ProtocolError> {
    validate_envelope_header(env, expected_stream)?;
    let mut last = (String::new(), 0u64);
    for (i, snap) in env.snapshots.iter().enumerate() {
        snapshot_want_seq(env, i, snap)?;
        last = validate_player_state_str_meta(snap.obs.get())
            .map_err(|_| ProtocolError("invalid_obs"))?;
    }
    Ok(last)
}

/// Parse + fully validate an envelope against the expected stream id.
pub fn decode_and_validate_envelope(
    bytes: &[u8],
    expected_stream: &str,
) -> Result<Envelope, ProtocolError> {
    let env = parse_envelope(bytes)?;
    validate_envelope(&env, expected_stream)?;
    Ok(env)
}

/// Parse + fully validate an envelope, also returning the latest snapshot's
/// `(player_name, tick)` so callers do not parse the latest `obs` twice.
pub fn decode_and_validate_envelope_with_meta(
    bytes: &[u8],
    expected_stream: &str,
) -> Result<(Envelope, String, u64), ProtocolError> {
    let env = parse_envelope(bytes)?;
    let (name, tick) = validate_envelope_with_meta(&env, expected_stream)?;
    Ok((env, name, tick))
}

/// Build an envelope from raw observation JSON strings (used by tests, the
/// loopback publish helper and fixtures).  `first_seq` must be >= 1.
pub fn build_envelope(
    stream_id: &str,
    session_id: &str,
    first_seq: u64,
    dropped: Option<u64>,
    obs_jsons: &[String],
) -> Result<Envelope, ProtocolError> {
    if obs_jsons.is_empty() || obs_jsons.len() > MAX_SNAPSHOTS || first_seq == 0 {
        return Err(ProtocolError("invalid_envelope"));
    }
    let mut snapshots = Vec::with_capacity(obs_jsons.len());
    for (i, raw) in obs_jsons.iter().enumerate() {
        // Validate here so builders cannot accidentally construct invalid wire
        // data; the server and client still re-validate on receipt.
        validate_player_state_str(raw).map_err(|_| ProtocolError("invalid_obs"))?;
        let seq = first_seq
            .checked_add(i as u64)
            .ok_or(ProtocolError("invalid_envelope"))?;
        let obs = RawValue::from_string(raw.clone()).map_err(|_| ProtocolError("invalid_obs"))?;
        snapshots.push(Snapshot { seq, obs });
    }
    let last_seq = first_seq + obs_jsons.len() as u64 - 1;
    Ok(Envelope {
        v: PROTOCOL_VERSION,
        kind: ENVELOPE_TYPE.to_string(),
        stream_id: stream_id.to_string(),
        session_id: session_id.to_string(),
        obs_schema: OBS_SCHEMA,
        obs_version: OBS_VERSION,
        first_seq,
        last_seq,
        dropped,
        snapshots,
    })
}

impl Heartbeat {
    pub fn new(stream_id: &str, session_id: Option<&str>, high_water: u64, ts: u64) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            kind: HEARTBEAT_TYPE.to_string(),
            stream_id: stream_id.to_string(),
            session_id: session_id.map(str::to_string),
            high_water,
            ts,
        }
    }

    pub fn validate(&self, expected_stream: &str) -> Result<(), ProtocolError> {
        if self.v != PROTOCOL_VERSION || self.kind != HEARTBEAT_TYPE {
            return Err(ProtocolError("invalid_heartbeat"));
        }
        if self.stream_id != expected_stream || !valid_stream_id(&self.stream_id) {
            return Err(ProtocolError("stream_mismatch"));
        }
        if let Some(ref s) = self.session_id {
            if !valid_session_id(s) {
                return Err(ProtocolError("invalid_heartbeat"));
            }
        }
        if self.high_water > i64::MAX as u64 {
            return Err(ProtocolError("invalid_heartbeat"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::STATE_SCHEMA;
    use serde_json::Value;

    fn valid_obs(tick: u64) -> String {
        format!(
            "{{\"schema\":2,\"obs_version\":2,\"mode\":\"player\",\"player_name\":\"bot\",\"player_connected\":true,\"tick\":{tick},\"pos\":{{\"x\":1.5,\"y\":2.5,\"z\":-3.5}},\"note\":\"caf\\u00e9 \\\"quoted\\\" \\\\ slash \\u0001\\u001f tab\\t\"}}"
        )
    }

    #[test]
    fn envelope_build_validate_and_compress_roundtrip_preserves_raw_obs() {
        let raws: Vec<String> = (1..=3).map(valid_obs).collect();
        let env = build_envelope("st_abc", "sess-1", 1, Some(2), &raws).unwrap();
        validate_envelope(&env, "st_abc").unwrap();
        assert_eq!(env.last_seq, 3);
        assert_eq!(env.dropped, Some(2));

        let compressed = compress_envelope(&env).unwrap();
        assert!(compressed.len() <= MAX_COMPRESSED_BYTES);
        let decompressed = decompress_publish_body(&compressed).unwrap();
        let decoded = decode_and_validate_envelope(&decompressed, "st_abc").unwrap();
        assert_eq!(decoded.snapshots.len(), 3);
        for (snap, raw) in decoded.snapshots.iter().zip(raws.iter()) {
            assert_eq!(snap.obs.get(), raw.as_str(), "raw obs JSON must be verbatim");
        }
        assert_eq!(decoded.dropped, Some(2));
    }

    #[test]
    fn binary_and_control_characters_survive_wire_roundtrip() {
        // Build a state with escaped control chars and unicode, then push it
        // through compression/parse/validate several times.
        let mut raw = valid_obs(7);
        raw = raw.replace("caf\\u00e9", "\\u00e9\\u4e2d\\ud83d\\ude00");
        let env = build_envelope("st_bin", "s", 5, None, &[raw.clone()]).unwrap();
        let wire = compress_envelope(&env).unwrap();
        let out = decompress_response_body(&wire).unwrap();
        let decoded = decode_and_validate_envelope(&out, "st_bin").unwrap();
        assert_eq!(decoded.snapshots[0].obs.get(), raw);
        let parsed: Value = serde_json::from_str(decoded.snapshots[0].obs.get()).unwrap();
        assert_eq!(parsed["schema"], serde_json::json!(STATE_SCHEMA));
    }

    #[test]
    fn rejects_malformed_deflate_and_wrong_validation() {
        assert_eq!(decompress_publish_body(b"not zlib"), Err(ProtocolError("invalid_deflate")));
        assert_eq!(decompress_publish_body(&[]), Err(ProtocolError("invalid_deflate")));

        let env = build_envelope("st_abc", "s", 1, None, &[valid_obs(1)]).unwrap();
        assert_eq!(validate_envelope(&env, "st_other"), Err(ProtocolError("stream_mismatch")));

        let mut bad = env.clone();
        bad.v = 2;
        assert!(validate_envelope(&bad, "st_abc").is_err());

        let mut bad = env.clone();
        bad.kind = "other".into();
        assert!(validate_envelope(&bad, "st_abc").is_err());

        let mut bad = env.clone();
        bad.obs_schema = 1;
        assert!(validate_envelope(&bad, "st_abc").is_err());

        let mut bad = env.clone();
        bad.last_seq = 2;
        assert!(validate_envelope(&bad, "st_abc").is_err());

        let mut bad = env.clone();
        bad.snapshots[0].seq = 2;
        assert_eq!(validate_envelope(&bad, "st_abc"), Err(ProtocolError("non_contiguous_sequences")));

        let mut bad = env.clone();
        bad.first_seq = 0;
        bad.last_seq = 0;
        bad.snapshots[0].seq = 0;
        assert!(validate_envelope(&bad, "st_abc").is_err());
    }

    #[test]
    fn enforces_snapshot_count_and_sequence_bounds() {
        let one = build_envelope("st_a", "s", 1, None, &[valid_obs(1)]).unwrap();
        let mut bad = one.clone();
        bad.snapshots.clear();
        bad.first_seq = 1;
        bad.last_seq = 1;
        assert!(validate_envelope(&bad, "st_a").is_err());

        let obs9: Vec<String> = (1..=9).map(valid_obs).collect();
        assert_eq!(
            build_envelope("st_a", "s", 1, None, &obs9).unwrap_err(),
            ProtocolError("invalid_envelope")
        );

        let obs8: Vec<String> = (1..=8).map(valid_obs).collect();
        let env8 = build_envelope("st_a", "s", 10, None, &obs8).unwrap();
        validate_envelope(&env8, "st_a").unwrap();
        assert_eq!(env8.last_seq, 17);

        // Overflowing last_seq span.
        let mut bad = env8.clone();
        bad.last_seq = u64::MAX;
        assert!(validate_envelope(&bad, "st_a").is_err());
    }

    #[test]
    fn envelope_meta_and_player_validation_preserve_error_precedence() {
        let raws = vec![valid_obs(7), valid_obs(9)];
        let env = build_envelope("st_abc", "s", 1, None, &raws).unwrap();
        assert_eq!(
            validate_envelope_with_meta(&env, "st_abc").unwrap(),
            ("bot".to_string(), 9)
        );
        let (decoded, name, tick) =
            decode_and_validate_envelope_with_meta(&serde_json::to_vec(&env).unwrap(), "st_abc")
                .unwrap();
        assert_eq!(decoded.last_seq, 2);
        assert_eq!((name.as_str(), tick), ("bot", 9));

        validate_envelope_for_player(&env, "st_abc", "bot").unwrap();
        assert_eq!(
            validate_envelope_for_player(&env, "st_abc", "eve"),
            Err(ProtocolError("player_mismatch"))
        );

        // A wrong player in one snapshot plus an invalid obs in a later one
        // must report invalid_obs (full validation precedes player mismatch).
        let mixed = Envelope {
            v: 1,
            kind: "batch".into(),
            stream_id: "st_abc".into(),
            session_id: "s".into(),
            obs_schema: 2,
            obs_version: 2,
            first_seq: 1,
            last_seq: 2,
            dropped: None,
            snapshots: vec![
                Snapshot {
                    seq: 1,
                    obs: RawValue::from_string(valid_obs(1)).unwrap(),
                },
                Snapshot {
                    seq: 2,
                    obs: RawValue::from_string("{\"schema\":2}".into()).unwrap(),
                },
            ],
        };
        assert_eq!(
            validate_envelope_for_player(&mixed, "st_abc", "eve"),
            Err(ProtocolError("invalid_obs"))
        );
    }

    #[test]
    fn malformed_envelope_structures_are_rejected_without_panic() {
        // Unknown field at envelope level.
        let text = r#"{"v":1,"type":"batch","stream_id":"st_a","session_id":"s","obs_schema":2,"obs_version":2,"first_seq":1,"last_seq":1,"extra":1,"snapshots":[]}"#;
        assert!(parse_envelope(text.as_bytes()).is_err());

        // Deep JSON inside obs is rejected by validation.
        let deep = format!("{}{}", "[".repeat(60), "]".repeat(60));
        let raw = format!(
            r#"{{"schema":2,"obs_version":2,"mode":"player","player_name":"bot","player_connected":false,"tick":1,"extra":{deep}}}"#
        );
        let env = Envelope {
            v: 1,
            kind: "batch".into(),
            stream_id: "st_a".into(),
            session_id: "s".into(),
            obs_schema: 2,
            obs_version: 2,
            first_seq: 1,
            last_seq: 1,
            dropped: None,
            snapshots: vec![Snapshot {
                seq: 1,
                obs: RawValue::from_string(raw).unwrap(),
            }],
        };
        assert_eq!(validate_envelope(&env, "st_a"), Err(ProtocolError("invalid_obs")));
    }

    #[test]
    fn decompression_bomb_is_capped_at_max_envelope() {
        let mut huge = Vec::with_capacity(1024 * 1024);
        huge.extend(std::iter::repeat(b' ').take(1024 * 1024));
        let bomb = zlib_compress(&huge).unwrap();
        assert!(bomb.len() < MAX_COMPRESSED_BYTES, "bomb compresses small");
        assert_eq!(decompress_publish_body(&bomb), Err(ProtocolError("envelope_too_large")));
        assert_eq!(
            zlib_decompress_limited(&bomb, MAX_ENVELOPE_BYTES),
            Err(DecompressError::TooLarge)
        );
    }

    #[test]
    fn compressed_and_decompressed_size_caps_are_enforced() {
        // Compressed input cap.
        let too_big = vec![0u8; MAX_COMPRESSED_BYTES + 1];
        assert_eq!(decompress_publish_body(&too_big), Err(ProtocolError("compressed_too_large")));

        // A JSON doc just over the decompressed limit.
        // Valid JSON padded with whitespace to just over 256 KiB; it
        // compresses well, so only the decompressed cap rejects it.
        let envelope = valid_envelope_json_with_ws();
        assert!(envelope.len() > MAX_ENVELOPE_BYTES);
        let compressed = zlib_compress(&envelope).unwrap();
        assert!(compressed.len() <= MAX_COMPRESSED_BYTES, "whitespace compresses well");
        assert_eq!(decompress_publish_body(&compressed), Err(ProtocolError("envelope_too_large")));

        // Compressing an envelope whose compressed form exceeds 64 KiB fails.
        let mut big_obs = valid_obs(1);
        // Arrays of 1000-char high-entropy strings are within the validator's
        // limits but barely compress, so the compressed body exceeds 64 KiB.
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut strings = Vec::new();
        let mut seed = 0x1234_5678u64;
        for _ in 0..220 {
            let mut s = String::with_capacity(1000);
            for _ in 0..1000 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                s.push(alphabet[((seed >> 33) as usize) % alphabet.len()] as char);
            }
            strings.push(format!("\"{s}\""));
        }
        let extra = format!(r#""pad":[{}]"#, strings.join(","));
        big_obs.pop();
        big_obs.push(',');
        big_obs.push_str(&extra);
        big_obs.push('}');
        let env = build_envelope("st_a", "s", 1, None, &[big_obs]).unwrap();
        let json = serialize_envelope(&env).unwrap();
        assert!(json.len() <= MAX_ENVELOPE_BYTES && json.len() > 64 * 1024);
        assert_eq!(compress_envelope(&env), Err(ProtocolError("compressed_too_large")));
    }

    fn valid_envelope_json_with_ws() -> Vec<u8> {
        let env = build_envelope("st_a", "s", 1, None, &[valid_obs(1)]).unwrap();
        let mut bytes = serialize_envelope(&env).unwrap();
        bytes.extend(std::iter::repeat(b' ').take(MAX_ENVELOPE_BYTES + 100 - bytes.len()));
        bytes
    }

    #[test]
    fn heartbeat_roundtrip_and_stream_binding() {
        let hb = Heartbeat::new("st_abc", Some("s-1"), 42, 1_700_000_000);
        hb.validate("st_abc").unwrap();
        let text = serde_json::to_string(&hb).unwrap();
        let parsed: Heartbeat = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.kind, "heartbeat");
        assert_eq!(parsed.high_water, 42);
        assert!(parsed.validate("st_other").is_err());
        let mut bad = hb.clone();
        bad.high_water = u64::MAX;
        assert!(bad.validate("st_abc").is_err());

        let hb_none = Heartbeat::new("st_abc", None, 0, 1);
        hb_none.validate("st_abc").unwrap();
        assert_eq!(serde_json::to_value(&hb_none).unwrap()["session_id"], Value::Null);
    }
}
