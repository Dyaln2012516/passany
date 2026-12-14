// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Pairing codes and the optional secret proof.
//!
//! A code is 8 case-sensitive characters from [A-Za-z0-9] with at least one
//! letter and one digit. Pairing runs SPAKE2 over code + secret key, bound to
//! the TLS exporter, so neither the code nor the secret crosses the wire.

use sha2::{Digest, Sha256};

pub const CODE_LEN: usize = 8;
const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// True for a well-formed 8-character code.
pub fn valid_code(code: &str) -> bool {
    code.len() == CODE_LEN
        && code.bytes().all(|b| b.is_ascii_alphanumeric())
        && code.bytes().any(|b| b.is_ascii_alphabetic())
        && code.bytes().any(|b| b.is_ascii_digit())
}

/// Builds a code from a random byte source, rejection-sampling so every
/// character is uniform over the 62-symbol alphabet.
pub fn code_from(mut next: impl FnMut() -> u8) -> String {
    loop {
        let mut out = String::with_capacity(CODE_LEN);
        while out.len() < CODE_LEN {
            let b = next();
            // 62 * 4 = 248: drop 248..=255 so the modulo is unbiased.
            if b < 248 {
                out.push(ALPHABET[(b % 62) as usize] as char);
            }
        }
        if valid_code(&out) {
            return out;
        }
    }
}

/// New code from the OS CSPRNG.
pub fn generate_code() -> String {
    let mut buf = [0u8; 64];
    let mut pos = buf.len();
    code_from(|| {
        if pos >= buf.len() {
            let _ = getrandom::getrandom(&mut buf);
            pos = 0;
        }
        pos += 1;
        buf[pos - 1]
    })
}

/// First and last two characters, the rest as dots.
pub fn mask_code(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    if chars.len() <= 4 {
        return "•".repeat(chars.len());
    }
    let mut out: String = chars[..2].iter().collect();
    out.push_str(&"•".repeat(chars.len() - 4));
    out.extend(&chars[chars.len() - 2..]);
    out
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let inner = Sha256::new()
        .chain_update(ipad)
        .chain_update(msg)
        .finalize();
    Sha256::new()
        .chain_update(opad)
        .chain_update(inner)
        .finalize()
        .into()
}

/// Proof the dialer sends. Empty when it has no secret to offer.
pub fn proof(secret: &str, code: &str, dialer: &[u8; 32], acceptor: &[u8; 32]) -> Vec<u8> {
    if secret.is_empty() {
        return Vec::new();
    }
    let mut msg = Vec::with_capacity(16 + code.len() + 64);
    msg.extend_from_slice(b"passany-pair-v2\0");
    msg.extend_from_slice(code.as_bytes());
    msg.push(0);
    msg.extend_from_slice(dialer);
    msg.extend_from_slice(acceptor);
    hmac_sha256(secret.as_bytes(), &msg).to_vec()
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    WrongCode,
    WrongSecret,
}

/// The acceptor's check of a pairing request.
pub fn check(
    my_code: &str,
    my_secret: &str,
    presented_code: &str,
    presented_proof: &[u8],
    dialer: &[u8; 32],
    acceptor: &[u8; 32],
) -> Verdict {
    if my_code.is_empty() || !ct_eq(my_code.as_bytes(), presented_code.as_bytes()) {
        return Verdict::WrongCode;
    }
    if my_secret.is_empty() {
        return Verdict::Ok;
    }
    let want = proof(my_secret, my_code, dialer, acceptor);
    if ct_eq(&want, presented_proof) {
        Verdict::Ok
    } else {
        Verdict::WrongSecret
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_eight_mixed_case_sensitive() {
        for _ in 0..200 {
            let c = generate_code();
            assert!(valid_code(&c), "{c}");
        }
        assert!(!valid_code("508845"));
        assert!(!valid_code("abcdefgh"));
        assert!(!valid_code("12345678"));
        assert!(!valid_code("Ab12-xyz"));
        assert!(valid_code("Ab3dE5gH"));
        // All-letter output from the sampler is rejected and redrawn.
        let mut bytes = [0u8, 1, 2, 3, 4, 5, 6, 7, 52, 1, 2, 3, 4, 5, 6, 7, 250, 0]
            .into_iter()
            .cycle();
        let c = code_from(|| bytes.next().unwrap());
        assert!(valid_code(&c), "{c}");
        assert_eq!(c, "0BCDEFGH");
    }

    #[test]
    fn mask_keeps_two_each_end() {
        assert_eq!(mask_code("Ab3dE59z"), "Ab••••9z");
        assert_eq!(mask_code("abc"), "•••");
    }

    #[test]
    fn hmac_matches_rfc4231_case2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn secret_and_code_checks() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        assert_eq!(check("Ab3dE59z", "", "Ab3dE59z", &[], &a, &b), Verdict::Ok);
        assert_eq!(
            check("Ab3dE59z", "", "ab3dE59z", &[], &a, &b),
            Verdict::WrongCode
        );
        assert_eq!(check("", "", "", &[], &a, &b), Verdict::WrongCode);
        let good = proof("s3cret", "Ab3dE59z", &a, &b);
        assert_eq!(
            check("Ab3dE59z", "s3cret", "Ab3dE59z", &good, &a, &b),
            Verdict::Ok
        );
        assert_eq!(
            check("Ab3dE59z", "s3cret", "Ab3dE59z", &[], &a, &b),
            Verdict::WrongSecret
        );
        let wrong = proof("other", "Ab3dE59z", &a, &b);
        assert_eq!(
            check("Ab3dE59z", "s3cret", "Ab3dE59z", &wrong, &a, &b),
            Verdict::WrongSecret
        );
        // Bound to the certificates: swapping roles breaks the proof.
        assert_eq!(
            check("Ab3dE59z", "s3cret", "Ab3dE59z", &good, &b, &a),
            Verdict::WrongSecret
        );
    }
}

// ---- PAKE pairing (v3) -------------------------------------------------

/// Marks a Hello whose proof field carries a SPAKE2 message instead of a code.
pub const PAKE_MARK: &str = "spake2";

/// Argon2id key derived from a secret, salted with the owner's certificate
/// fingerprint. This is what the owner stores instead of the secret.
pub fn secret_key(secret: &str, owner_fp: &[u8; 32]) -> Vec<u8> {
    if secret.is_empty() {
        return Vec::new();
    }
    use argon2::{Algorithm, Argon2, Params, Version};
    let mut salt = b"passany-secret-v1\0".to_vec();
    salt.extend_from_slice(owner_fp);
    let salt = {
        use sha2::Digest;
        sha2::Sha256::digest(&salt)
    };
    let params = Params::new(8 * 1024, 3, 1, Some(32)).expect("argon2 params");
    let mut out = vec![0u8; 32];
    let _ = Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(
        secret.as_bytes(),
        &salt,
        &mut out,
    );
    out
}

/// SPAKE2 password: the owner's code plus the stored secret key (if any).
pub fn pake_password(code: &str, key: &[u8]) -> Vec<u8> {
    let mut pw = b"passany-pake-v3\0".to_vec();
    pw.extend_from_slice(code.as_bytes());
    pw.push(0);
    pw.extend_from_slice(key);
    pw
}

fn hexs(fp: &[u8; 32]) -> Vec<u8> {
    fp.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .into_bytes()
}

pub type PakeState = spake2::Spake2<spake2::Ed25519Group>;

/// Requester side: A = requester fingerprint, B = owner fingerprint.
pub fn pake_start_requester(
    pw: &[u8],
    requester: &[u8; 32],
    owner: &[u8; 32],
) -> (PakeState, Vec<u8>) {
    spake2::Spake2::<spake2::Ed25519Group>::start_a(
        &spake2::Password::new(pw),
        &spake2::Identity::new(&hexs(requester)),
        &spake2::Identity::new(&hexs(owner)),
    )
}

pub fn pake_start_owner(pw: &[u8], requester: &[u8; 32], owner: &[u8; 32]) -> (PakeState, Vec<u8>) {
    spake2::Spake2::<spake2::Ed25519Group>::start_b(
        &spake2::Password::new(pw),
        &spake2::Identity::new(&hexs(requester)),
        &spake2::Identity::new(&hexs(owner)),
    )
}

pub fn pake_finish(state: PakeState, inbound: &[u8]) -> Option<Vec<u8>> {
    state.finish(inbound).ok()
}

/// Key confirmation bound to the TLS session (exporter) and a role label.
pub fn confirm(key: &[u8], role: &[u8], exporter: &[u8]) -> Vec<u8> {
    let mut msg = b"passany-confirm-v3\0".to_vec();
    msg.extend_from_slice(role);
    msg.push(0);
    msg.extend_from_slice(exporter);
    hmac_sha256(key, &msg).to_vec()
}

/// Failed-pairing limiter: per IP backoff after 5 failures, plus a global cap.
#[derive(Default)]
pub struct Limiter {
    per_ip: std::collections::HashMap<std::net::IpAddr, (u32, std::time::Instant)>,
    global: std::collections::VecDeque<std::time::Instant>,
}

pub const MAX_FAILS: u32 = 5;
const GLOBAL_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);
const GLOBAL_MAX: usize = 20;

impl Limiter {
    /// Seconds still locked out for this address, if any.
    pub fn locked(&mut self, ip: std::net::IpAddr, now: std::time::Instant) -> Option<u64> {
        while self
            .global
            .front()
            .is_some_and(|t| now.duration_since(*t) > GLOBAL_WINDOW)
        {
            self.global.pop_front();
        }
        if self.global.len() >= GLOBAL_MAX {
            let oldest = *self.global.front()?;
            return Some(
                (GLOBAL_WINDOW - now.duration_since(oldest))
                    .as_secs()
                    .max(1),
            );
        }
        let (fails, last) = *self.per_ip.get(&ip)?;
        if fails < MAX_FAILS {
            return None;
        }
        // 30 s, doubling per extra failure, capped at one hour.
        let wait = 30u64 << (fails - MAX_FAILS).min(7);
        let wait = std::time::Duration::from_secs(wait.min(3600));
        let gone = now.duration_since(last);
        (gone < wait).then(|| (wait - gone).as_secs().max(1))
    }

    pub fn fail(&mut self, ip: std::net::IpAddr, now: std::time::Instant) -> u32 {
        self.global.push_back(now);
        let e = self.per_ip.entry(ip).or_insert((0, now));
        e.0 += 1;
        e.1 = now;
        e.0
    }

    pub fn success(&mut self, ip: std::net::IpAddr) {
        self.per_ip.remove(&ip);
    }
}

#[cfg(test)]
mod pake_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn run(owner_pw: &[u8], req_pw: &[u8], exp_a: &[u8], exp_b: &[u8]) -> bool {
        let (r, o) = ([1u8; 32], [2u8; 32]);
        let (rs, a) = pake_start_requester(req_pw, &r, &o);
        let (os, b) = pake_start_owner(owner_pw, &r, &o);
        let ko = pake_finish(os, &a).unwrap();
        let kr = pake_finish(rs, &b).unwrap();
        ct_eq(
            &confirm(&ko, b"owner", exp_b),
            &confirm(&kr, b"owner", exp_a),
        ) && ct_eq(&confirm(&kr, b"req", exp_a), &confirm(&ko, b"req", exp_b))
    }

    #[test]
    fn pake_needs_same_code_and_secret_and_session() {
        let o = [2u8; 32];
        let k = secret_key("pw", &o);
        assert_eq!(k.len(), 32);
        assert_ne!(k, secret_key("pw", &[3u8; 32]));
        assert!(secret_key("", &o).is_empty());
        let good = pake_password("Ab3dE6gH", &k);
        assert!(run(&good, &good, b"x", b"x"));
        assert!(!run(&good, &pake_password("Ab3dE6gX", &k), b"x", b"x"));
        assert!(!run(
            &good,
            &pake_password("Ab3dE6gH", &secret_key("bad", &o)),
            b"x",
            b"x"
        ));
        assert!(!run(&good, &pake_password("Ab3dE6gH", &[]), b"x", b"x"));
        // A relay with two TLS sessions has two different exporters.
        assert!(!run(&good, &good, b"x", b"y"));
    }

    #[test]
    fn limiter_locks_after_five_failures_and_backs_off() {
        let mut l = Limiter::default();
        let ip: std::net::IpAddr = "10.0.0.9".parse().unwrap();
        let t = Instant::now();
        for _ in 0..4 {
            l.fail(ip, t);
            assert!(l.locked(ip, t).is_none());
        }
        l.fail(ip, t);
        assert!(l.locked(ip, t).is_some());
        assert!(l.locked(ip, t + Duration::from_secs(31)).is_none());
        l.fail(ip, t + Duration::from_secs(31));
        assert!(l.locked(ip, t + Duration::from_secs(80)).is_some());
        let other: std::net::IpAddr = "10.0.0.10".parse().unwrap();
        assert!(l.locked(other, t).is_none());
        for _ in 0..20 {
            l.fail(other, t);
        }
        let third: std::net::IpAddr = "10.0.0.11".parse().unwrap();
        assert!(l.locked(third, t).is_some(), "global cap");
        l.success(ip);
    }
}
