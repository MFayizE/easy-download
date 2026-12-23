//! Remote API keys: format, Argon2id verifiers, the P1 verified-key cache and generation.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher as _, PasswordVerifier as _};
use argon2::{Algorithm, Argon2, Params, Version};
use dm_protocol::v1::RemoteScope;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::error::IpcError;

/// Argon2id memory cost floor (`19 MiB`).
pub const ARGON2_M_KIB: u32 = 19_456;
/// Argon2id iterations.
pub const ARGON2_T: u32 = 2;
/// Argon2id lanes.
pub const ARGON2_P: u32 = 1;
/// Derived output length.
pub const ARGON2_OUT_LEN: usize = 32;
/// Salt length (generated from the workspace `getrandom`).
pub const SALT_LEN: usize = 16;
/// Credentials longer than this are rejected before any parsing or hashing (P1).
pub const MAX_CREDENTIAL_BYTES: usize = 256;
/// Verified-key cache capacity.
pub const CACHE_CAPACITY: usize = 64;
/// Verified-key cache time-to-live.
pub const CACHE_TTL: Duration = Duration::from_secs(60);

const KEY_PREFIX: &str = "ddk_";
const ID8_LEN: usize = 8;
const SECRET_LEN: usize = 43;
const ID_ALPHABET: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";
const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The Argon2id instance used for BOTH real verifiers and the dummy verifier (parameter parity).
fn argon2() -> Result<Argon2<'static>, IpcError> {
    let params = Params::new(ARGON2_M_KIB, ARGON2_T, ARGON2_P, Some(ARGON2_OUT_LEN))
        .map_err(|e| IpcError::Protocol(format!("invalid Argon2 parameters: {e}")))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// `(id8, secret43)` borrowed from a raw key string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedKey<'a> {
    pub id8: &'a str,
    pub secret: &'a str,
}

/// Parses `ddk_<id8>_<secret43>` (`id8` = `[0-9a-v]{8}`, `secret43` = base64url). `None` for any
/// other shape. Callers MUST apply [`MAX_CREDENTIAL_BYTES`] first.
#[must_use]
pub fn parse_key(raw: &str) -> Option<ParsedKey<'_>> {
    if raw.len() != KEY_PREFIX.len() + ID8_LEN + 1 + SECRET_LEN {
        return None;
    }
    let rest = raw.strip_prefix(KEY_PREFIX)?;
    // Checked: the key of a login is any text, and a character may lie across this position.
    let (id8, secret) = rest.split_at_checked(ID8_LEN)?;
    let secret = secret.strip_prefix('_')?;
    if !id8.bytes().all(|b| ID_ALPHABET.contains(&b)) {
        return None;
    }
    if !secret.bytes().all(|b| B64URL.contains(&b)) {
        return None;
    }
    Some(ParsedKey { id8, secret })
}

/// Extracts the token from `Authorization: Bearer <token>` (exact scheme, single space,
/// no surrounding whitespace, `<= MAX_CREDENTIAL_BYTES`).
#[must_use]
pub fn parse_bearer(header: &str) -> Option<&str> {
    if header.len() > MAX_CREDENTIAL_BYTES {
        return None;
    }
    let token = header.strip_prefix("Bearer ")?;
    if token.is_empty()
        || token
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    Some(token)
}

/// A freshly generated key (the only moment `full` exists in plaintext).
pub struct GeneratedKey {
    pub id8: String,
    pub full: String,
}

fn fill_random(buf: &mut [u8]) -> Result<(), IpcError> {
    getrandom::fill(buf).map_err(|e| IpcError::Protocol(format!("OS CSPRNG failed: {e}")))
}

fn b64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(B64URL[((n >> shift) & 0x3f) as usize]));
            }
        }
    }
    out
}

/// Generates `ddk_<id8>_<secret43>` from 5 + 32 CSPRNG bytes.
pub fn generate_key() -> Result<GeneratedKey, IpcError> {
    let mut idb = [0u8; ID8_LEN];
    fill_random(&mut idb)?;
    let id8: String = idb
        .iter()
        .map(|b| char::from(ID_ALPHABET[usize::from(b & 31)]))
        .collect();
    let mut secret = [0u8; 32];
    fill_random(&mut secret)?;
    let secret43 = b64url(&secret);
    debug_assert_eq!(secret43.len(), SECRET_LEN);
    Ok(GeneratedKey {
        full: format!("{KEY_PREFIX}{id8}_{secret43}"),
        id8,
    })
}

/// Hashes the secret part into an Argon2id PHC string (blocking: call from `spawn_blocking`).
pub fn hash_secret(secret: &str) -> Result<String, IpcError> {
    let mut salt = [0u8; SALT_LEN];
    fill_random(&mut salt)?;
    let phc = argon2()?
        .hash_password_with_salt(secret.as_bytes(), &salt)
        .map_err(|e| IpcError::Protocol(format!("argon2 hashing failed: {e}")))?;
    Ok(phc.to_string())
}

/// Verifies `secret` against a stored PHC string (blocking). Any malformed PHC => `false`.
#[must_use]
pub fn verify_secret(phc: &str, secret: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return false;
    };
    argon2().is_ok_and(|a| a.verify_password(secret.as_bytes(), &parsed).is_ok())
}

/// Builds the dummy verifier used for unknown / revoked ids (same `(m, t, p)` as real keys).
pub fn dummy_phc() -> Result<String, IpcError> {
    let mut filler = [0u8; 24];
    fill_random(&mut filler)?;
    hash_secret(&b64url(&filler))
}

/// Extracts `(m, t, p)` from a PHC string (used by the parameter-parity test).
#[must_use]
pub fn phc_params(phc: &str) -> Option<(u32, u32, u32)> {
    let parsed = PasswordHash::new(phc).ok()?;
    let get = |name: &str| -> Option<u32> {
        parsed
            .params
            .iter()
            .find(|(k, _)| k.as_str() == name)?
            .1
            .decimal()
            .ok()
    };
    Some((get("m")?, get("t")?, get("p")?))
}

/// `SHA-256(full raw key)` — the verified-key cache index.
#[must_use]
pub fn key_digest(raw: &str) -> [u8; 32] {
    Sha256::digest(raw.as_bytes()).into()
}

#[derive(Debug, Clone)]
struct CacheEntry {
    digest: [u8; 32],
    id8: String,
    scope: RemoteScope,
    inserted: Instant,
}

/// Bounded verified-key cache (P1): `<= 64` entries, `60 s` TTL, in-memory only. Lookups scan
/// **every** entry with `subtle::ConstantTimeEq` and never exit early.
#[derive(Debug, Default)]
pub struct VerifiedKeyCache {
    entries: Mutex<Vec<CacheEntry>>,
}

impl VerifiedKeyCache {
    /// Returns `(id8, scope)` for a fresh matching entry.
    pub fn lookup(&self, digest: &[u8; 32], now: Instant) -> Option<(String, RemoteScope)> {
        let mut entries = self.entries.lock().ok()?;
        entries.retain(|e| now.duration_since(e.inserted) < CACHE_TTL);
        let mut found: Option<usize> = None;
        for (i, e) in entries.iter().enumerate() {
            if bool::from(e.digest.ct_eq(digest)) {
                found = Some(i);
            }
        }
        found.map(|i| (entries[i].id8.clone(), entries[i].scope))
    }

    /// Inserts (or refreshes) an entry, evicting the oldest at capacity.
    pub fn insert(&self, digest: [u8; 32], id8: &str, scope: RemoteScope, now: Instant) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.retain(|e| now.duration_since(e.inserted) < CACHE_TTL && e.digest != digest);
        if entries.len() >= CACHE_CAPACITY
            && let Some(oldest) = entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.inserted)
                .map(|(i, _)| i)
        {
            entries.remove(oldest);
        }
        entries.push(CacheEntry {
            digest,
            id8: id8.to_owned(),
            scope,
            inserted: now,
        });
    }

    /// Immediately evicts every entry issued for `id8` (key revocation).
    pub fn evict_id8(&self, id8: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|e| e.id8 != id8);
        }
    }

    /// Drops everything (shutdown).
    pub fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }

    /// Entry count (tests).
    pub fn len(&self) -> usize {
        self.entries.lock().map_or(0, |e| e.len())
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_parse_and_have_exact_shape() {
        let k = generate_key().unwrap();
        assert_eq!(k.full.len(), "ddk_".len() + 8 + 1 + 43);
        let p = parse_key(&k.full).unwrap();
        assert_eq!(p.id8, k.id8);
        assert_ne!(generate_key().unwrap().full, k.full);
    }

    #[test]
    fn malformed_keys_are_rejected() {
        let good = generate_key().unwrap().full;
        for bad in [
            String::new(),
            "ddk_".into(),
            good[1..].to_owned(),
            format!("{good}x"),
            good.replacen("ddk_", "ddx_", 1),
            good.replacen('_', "-", 2),
            format!("{}!{}", &good[..20], &good[21..]),
            good.to_uppercase(),
        ] {
            assert!(parse_key(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_key_with_a_character_across_a_boundary_is_rejected() {
        let good = generate_key().unwrap().full;
        for at in 0..good.len() - 2 {
            for wide in ["\u{420}", "\u{20ac}", "\u{1f511}"] {
                let Some(rest) = good.get(at + wide.len()..) else {
                    continue;
                };
                let bad = format!("{}{wide}{rest}", &good[..at]);
                assert_eq!(bad.len(), good.len());
                assert!(parse_key(&bad).is_none(), "{bad}");
            }
        }
    }

    #[test]
    fn bearer_parsing_is_strict() {
        assert_eq!(parse_bearer("Bearer abc"), Some("abc"));
        for bad in [
            "bearer abc",
            "Bearer",
            "Bearer ",
            "Bearer  abc",
            "Bearer abc ",
            "Basic abc",
            "Bearer a b",
            "Bearer a\tb",
        ] {
            assert!(parse_bearer(bad).is_none(), "{bad:?}");
        }
        assert!(parse_bearer(&format!("Bearer {}", "a".repeat(MAX_CREDENTIAL_BYTES))).is_none());
        assert!(
            parse_bearer(&format!("Bearer {}", "a".repeat(MAX_CREDENTIAL_BYTES - 7))).is_some()
        );
    }

    #[test]
    fn argon2_round_trip_and_parameter_parity_between_real_and_dummy() {
        let key = generate_key().unwrap();
        let secret = parse_key(&key.full).unwrap().secret.to_owned();
        let phc = hash_secret(&secret).unwrap();
        assert!(phc.starts_with("$argon2id$v=19$"));
        assert!(verify_secret(&phc, &secret));
        assert!(!verify_secret(&phc, "wrong-secret"));
        assert!(!verify_secret("not a phc", &secret));
        let dummy = dummy_phc().unwrap();
        assert_eq!(phc_params(&phc), Some((ARGON2_M_KIB, ARGON2_T, ARGON2_P)));
        assert_eq!(
            phc_params(&dummy),
            phc_params(&phc),
            "dummy must use real-key parameters"
        );
        assert_ne!(dummy, phc);
    }

    #[test]
    fn cache_ttl_capacity_eviction_and_isolation() {
        let c = VerifiedKeyCache::default();
        let t0 = Instant::now();
        let d1 = key_digest("k1");
        c.insert(d1, "aaaaaaaa", RemoteScope::Control, t0);
        assert_eq!(
            c.lookup(&d1, t0).unwrap(),
            ("aaaaaaaa".to_owned(), RemoteScope::Control)
        );
        assert!(c.lookup(&key_digest("k2"), t0).is_none());
        assert!(
            c.lookup(&d1, t0 + CACHE_TTL + Duration::from_secs(1))
                .is_none(),
            "TTL"
        );
        for i in 0..(CACHE_CAPACITY + 10) {
            c.insert(
                key_digest(&format!("key{i}")),
                "bbbbbbbb",
                RemoteScope::Read,
                t0 + Duration::from_millis(i as u64),
            );
        }
        assert_eq!(c.len(), CACHE_CAPACITY);
        c.evict_id8("bbbbbbbb");
        assert!(c.is_empty());
        c.insert(d1, "cccccccc", RemoteScope::Admin, t0);
        c.clear();
        assert!(c.lookup(&d1, t0).is_none());
    }
}
