//! Small crypto helpers: opaque token generation, hashing, constant-time compare.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// 256 bits of OS randomness, URL-safe. Used for refresh/email/reset tokens.
pub fn random_token() -> String {
    let mut buf = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// Only the hash of a token is ever stored, so a database leak does not leak live tokens.
pub fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

/// Bachs signs `"{timestamp}.{raw_body}"` with HMAC-SHA256 (hex) using the endpoint signing secret.
/// `X-Bachs-Signature-V2` looks like `t=<ts>,v1=<sig>[,v1=<sig>...]`; several `v1` values are
/// present while a secret is being rotated. Any match is accepted. Deliveries more than
/// `tolerance_secs` away from `now` are rejected (replay protection). Constant-time compare.
pub fn verify_bachs_signature(secret: &str, raw_body: &[u8], header_v2: &str, now: i64, tolerance_secs: i64) -> bool {
    let mut ts: Option<&str> = None;
    let mut sigs: Vec<&str> = Vec::new();
    for part in header_v2.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => ts = Some(v),
            Some(("v1", v)) => sigs.push(v),
            _ => {}
        }
    }
    let Some(ts) = ts else { return false };
    let Ok(t) = ts.parse::<i64>() else { return false };
    if (now - t).abs() > tolerance_secs || sigs.is_empty() || secret.is_empty() {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(ts.as_bytes());
    mac.update(b".");
    mac.update(raw_body);
    let expected = hex::encode(mac.finalize().into_bytes());
    sigs.iter()
        .fold(false, |ok, s| ok | ct_eq(expected.as_bytes(), s.trim().to_ascii_lowercase().as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_and_long() {
        let a = random_token();
        let b = random_token();
        assert_ne!(a, b);
        assert!(a.len() >= 43);
    }

    #[test]
    fn bachs_signature_roundtrip() {
        let secret = "whsec_test";
        let body = br#"{"id":"evt_1"}"#;
        let now = 1_800_000_000i64;
        let mk = |s: &str, ts: i64| {
            let mut mac = Hmac::<Sha256>::new_from_slice(s.as_bytes()).unwrap();
            mac.update(format!("{ts}.").as_bytes());
            mac.update(body);
            hex::encode(mac.finalize().into_bytes())
        };
        let good = format!("t={now},v1={}", mk(secret, now));
        assert!(verify_bachs_signature(secret, body, &good, now, 300));
        // rotation: old + new secret both listed
        let rot = format!("t={now},v1={},v1={}", mk("old", now), mk(secret, now));
        assert!(verify_bachs_signature(secret, body, &rot, now, 300));
        assert!(!verify_bachs_signature(secret, b"tampered", &good, now, 300));
        assert!(!verify_bachs_signature("other", body, &good, now, 300));
        assert!(!verify_bachs_signature(secret, body, "", now, 300));
        assert!(!verify_bachs_signature("", body, &good, now, 300));
        // stale / future timestamps
        let old = format!("t={},v1={}", now - 1000, mk(secret, now - 1000));
        assert!(!verify_bachs_signature(secret, body, &old, now, 300));
        let fut = format!("t={},v1={}", now + 1000, mk(secret, now + 1000));
        assert!(!verify_bachs_signature(secret, body, &fut, now, 300));
    }
}
