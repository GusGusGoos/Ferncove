//! Tokens, hashing, constant-time comparison, validation helpers and the
//! per-stream publish token bucket.

use anyhow::Result;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::time::Instant;
use subtle::ConstantTimeEq;

/// 32 random bytes = 256 bits for publish / join / subscribe tokens.
pub const TOKEN_RANDOM_BYTES: usize = 32;
/// 16 random bytes = 128 bits for the opaque stream id.
pub const STREAM_ID_RANDOM_BYTES: usize = 16;

pub fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).map_err(|e| anyhow::anyhow!("system random source: {e}"))?;
    Ok(buf)
}

pub fn random_token(prefix: &str) -> Result<String> {
    Ok(format!(
        "{prefix}{}",
        URL_SAFE_NO_PAD.encode(random_bytes(TOKEN_RANDOM_BYTES)?)
    ))
}

pub fn random_stream_id() -> Result<String> {
    Ok(format!(
        "st_{}",
        URL_SAFE_NO_PAD.encode(random_bytes(STREAM_ID_RANDOM_BYTES)?)
    ))
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

/// Only the SHA-256 of a token is ever stored or persisted.
pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    bool::from(ab.ct_eq(bb))
}

pub fn verify_token(token: &str, stored_sha256_hex: &str) -> bool {
    constant_time_eq(&hash_token(token), stored_sha256_hex)
}

pub fn valid_stream_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_session_id(s: &str) -> bool {
    valid_stream_id(s)
}

/// Generated and operator-supplied credentials use the same alphabet.
pub fn valid_token(s: &str) -> bool {
    s.len() >= 16
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_agent_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

pub fn valid_client_nonce(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-'))
}

pub fn valid_label(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && !s.chars().any(|c| c.is_control())
        && s.trim() == s
}

/// Token bucket: ~25 requests/s, burst 50, per stream. Memory only.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    tokens: f64,
    capacity: f64,
    rate_per_sec: f64,
    last: Instant,
}

pub const PUBLISH_RATE_PER_SEC: f64 = 25.0;
pub const PUBLISH_BURST: f64 = 50.0;

impl TokenBucket {
    pub fn new(now: Instant) -> Self {
        Self {
            tokens: PUBLISH_BURST,
            capacity: PUBLISH_BURST,
            rate_per_sec: PUBLISH_RATE_PER_SEC,
            last: now,
        }
    }

    pub fn try_acquire(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last);
        if !elapsed.is_zero() {
            self.tokens = (self.tokens + elapsed.as_secs_f64() * self.rate_per_sec)
                .min(self.capacity);
            self.last = now;
        }
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tokens_are_random_and_fit_the_alphabet() {
        let a = random_token("mgp_").unwrap();
        let b = random_token("mgp_").unwrap();
        assert_ne!(a, b);
        assert!(valid_token(&a) && valid_token(&b));
        assert!(a.starts_with("mgp_"));
        assert_eq!(a.len(), 4 + 43);
        let sid = random_stream_id().unwrap();
        assert!(valid_stream_id(&sid));
        assert_ne!(sid, random_stream_id().unwrap());
    }

    #[test]
    fn hashes_compare_constant_time_style_and_reject_wrong_tokens() {
        let t = random_token("mgp_").unwrap();
        let h = hash_token(&t);
        assert_eq!(h.len(), 64);
        assert!(verify_token(&t, &h));
        assert!(!verify_token("mgp_wrong", &h));
        assert!(!verify_token(&t, "not-a-hash"));
        let mut other = t.clone();
        other.pop();
        other.push(if t.ends_with('A') { 'B' } else { 'A' });
        assert!(!verify_token(&other, &h));
    }

    #[test]
    fn token_bucket_allows_burst_then_refills() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(t0);
        for i in 0..50 {
            assert!(b.try_acquire(t0), "burst token {i} should pass");
        }
        assert!(!b.try_acquire(t0), "burst must be exhausted");
        // 25/s => one token every 40ms.
        assert!(!b.try_acquire(t0 + Duration::from_millis(39)));
        assert!(b.try_acquire(t0 + Duration::from_millis(40)));
        assert!(!b.try_acquire(t0 + Duration::from_millis(40)));
        assert!(b.try_acquire(t0 + Duration::from_millis(80)));
        // Long idle clamps to capacity.
        let later = t0 + Duration::from_secs(1000);
        for _ in 0..50 {
            assert!(b.try_acquire(later));
        }
        assert!(!b.try_acquire(later));
    }
}
