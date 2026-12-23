//! In-memory cookie sessions (OQ-6.7): `<= 64`, `30 min` idle, `12 h` absolute, rotated on login,
//! each linked to the issuing API key (`key_id8`) so revocation invalidates cookies instantly.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dm_protocol::v1::RemoteScope;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

/// Maximum concurrent sessions.
pub const MAX_SESSIONS: usize = 64;
/// Idle timeout.
pub const IDLE_TIMEOUT: Duration = Duration::from_mins(30);
/// Absolute lifetime.
pub const ABSOLUTE_TIMEOUT: Duration = Duration::from_hours(12);
/// Cookie name (`__Host-` prefix: Secure, Path=/, no Domain) without an instance suffix.
pub const COOKIE_NAME: &str = "__Host-downdeck_session";

#[derive(Debug, Clone)]
struct SessionEntry {
    key_id8: String,
    scope: RemoteScope,
    csrf: String,
    created: Instant,
    last_seen: Instant,
}

/// What an authenticated cookie request resolves to.
#[derive(Debug, Clone)]
pub struct SessionView {
    pub key_id8: String,
    pub scope: RemoteScope,
    pub csrf: String,
    pub expires_in: Duration,
    /// Stable per-session key (hex SHA-256 of the id) for per-session limits.
    pub session_key: String,
}

/// Session id => entry store keyed by `SHA-256(id)`.
#[derive(Debug, Default)]
pub struct SessionStore {
    map: Mutex<HashMap<[u8; 32], SessionEntry>>,
}

fn digest(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// `true` for a syntactically valid session id / csrf token (64 lowercase hex chars).
#[must_use]
pub fn is_token_shape(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 256-bit random token as 64 lowercase hex chars.
pub fn random_token() -> Result<String, getrandom::Error> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b)?;
    Ok(hex(&b))
}

impl SessionStore {
    /// Creates a session, returning `(cookie id, csrf token)`. At capacity the least recently
    /// used session is evicted. `replace` (the caller's previous cookie id) is removed
    /// first so every login rotates the session.
    pub fn create(
        &self,
        key_id8: &str,
        scope: RemoteScope,
        replace: Option<&str>,
        now: Instant,
    ) -> Result<(String, String), getrandom::Error> {
        let id = random_token()?;
        let csrf = random_token()?;
        if let Ok(mut map) = self.map.lock() {
            if let Some(old) = replace {
                map.remove(&digest(old));
            }
            map.retain(|_, e| !expired(e, now));
            if map.len() >= MAX_SESSIONS
                && let Some(lru) = map.iter().min_by_key(|(_, e)| e.last_seen).map(|(k, _)| *k)
            {
                map.remove(&lru);
            }
            map.insert(
                digest(&id),
                SessionEntry {
                    key_id8: key_id8.to_owned(),
                    scope,
                    csrf: csrf.clone(),
                    created: now,
                    last_seen: now,
                },
            );
        }
        Ok((id, csrf))
    }

    /// Looks a session up (refreshing the idle timer). Expired sessions are removed.
    pub fn lookup(&self, id: &str, now: Instant) -> Option<SessionView> {
        if !is_token_shape(id) {
            return None;
        }
        let mut map = self.map.lock().ok()?;
        let key = digest(id);
        let e = map.get_mut(&key)?;
        if expired(e, now) {
            map.remove(&key);
            return None;
        }
        e.last_seen = now;
        let remaining_idle = IDLE_TIMEOUT.saturating_sub(now.duration_since(e.last_seen));
        let remaining_abs = ABSOLUTE_TIMEOUT.saturating_sub(now.duration_since(e.created));
        Some(SessionView {
            key_id8: e.key_id8.clone(),
            scope: e.scope,
            csrf: e.csrf.clone(),
            expires_in: remaining_idle.min(remaining_abs),
            session_key: hex(&key[..16]),
        })
    }

    /// Removes one session; `true` if it existed.
    pub fn remove(&self, id: &str) -> bool {
        self.map
            .lock()
            .is_ok_and(|mut m| m.remove(&digest(id)).is_some())
    }

    /// Removes every session issued from `key_id8` (key revocation); returns how many.
    pub fn revoke_key(&self, key_id8: &str) -> usize {
        self.map.lock().map_or(0, |mut m| {
            let before = m.len();
            m.retain(|_, e| e.key_id8 != key_id8);
            before - m.len()
        })
    }

    /// Drops all sessions (shutdown).
    pub fn clear(&self) {
        if let Ok(mut m) = self.map.lock() {
            m.clear();
        }
    }

    /// Live session count (tests).
    pub fn len(&self) -> usize {
        self.map.lock().map_or(0, |m| m.len())
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn expired(e: &SessionEntry, now: Instant) -> bool {
    now.duration_since(e.last_seen) >= IDLE_TIMEOUT
        || now.duration_since(e.created) >= ABSOLUTE_TIMEOUT
}

/// Constant-time equality of two same-shape tokens (length mismatch => `false`).
#[must_use]
pub fn tokens_equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// Extracts the value of cookie `name` from a `Cookie` header (exact name match, first wins,
/// rejects control characters). Never panics on arbitrary input.
#[must_use]
pub fn parse_cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    if header.len() > 4096 || header.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
        return None;
    }
    header.split(';').find_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        (k == name).then_some(v.trim_matches('"'))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn create_lookup_rotate_expire() {
        let s = SessionStore::default();
        let t0 = Instant::now();
        let (id, csrf) = s
            .create("aaaaaaaa", RemoteScope::Control, None, t0)
            .unwrap();
        assert!(is_token_shape(&id) && is_token_shape(&csrf) && id != csrf);
        let v = s.lookup(&id, t0).unwrap();
        assert_eq!(
            (v.key_id8.as_str(), v.scope),
            ("aaaaaaaa", RemoteScope::Control)
        );
        assert!(tokens_equal(&v.csrf, &csrf));
        let (id2, _) = s
            .create("aaaaaaaa", RemoteScope::Control, Some(&id), t0)
            .unwrap();
        assert!(
            s.lookup(&id, t0).is_none(),
            "login rotates the previous session"
        );
        assert!(s.lookup(&id2, t0).is_some());
        assert!(
            s.lookup(&id2, t0 + IDLE_TIMEOUT + Duration::from_secs(1))
                .is_none()
        );
    }

    #[test]
    fn idle_refresh_does_not_extend_past_the_absolute_limit() {
        let s = SessionStore::default();
        let t0 = Instant::now();
        let (id, _) = s.create("bbbbbbbb", RemoteScope::Read, None, t0).unwrap();
        let mut t = t0;
        // Keep the session alive with a touch every 20 minutes while strictly inside the limit.
        while t.duration_since(t0) + Duration::from_mins(21) < ABSOLUTE_TIMEOUT {
            t += Duration::from_mins(20);
            assert!(s.lookup(&id, t).is_some());
        }
        assert!(
            s.lookup(&id, t0 + ABSOLUTE_TIMEOUT + Duration::from_secs(1))
                .is_none()
        );
    }

    #[test]
    fn capacity_is_bounded_and_revoke_key_evicts_all_sessions() {
        let s = SessionStore::default();
        let t0 = Instant::now();
        let mut ids = Vec::new();
        for i in 0..(MAX_SESSIONS + 5) {
            let (id, _) = s
                .create(
                    "cccccccc",
                    RemoteScope::Read,
                    None,
                    t0 + Duration::from_millis(i as u64),
                )
                .unwrap();
            ids.push(id);
        }
        assert_eq!(s.len(), MAX_SESSIONS);
        assert!(
            s.lookup(&ids[0], t0 + Duration::from_secs(1)).is_none(),
            "LRU evicted"
        );
        let (other, _) = s.create("dddddddd", RemoteScope::Admin, None, t0).unwrap();
        assert_eq!(s.revoke_key("cccccccc"), MAX_SESSIONS - 1);
        assert!(s.lookup(&other, t0).is_some());
        assert!(s.remove(&other));
        assert!(s.is_empty());
    }

    #[test]
    fn malformed_ids_never_match() {
        let s = SessionStore::default();
        assert!(s.lookup("", Instant::now()).is_none());
        assert!(s.lookup(&"A".repeat(64), Instant::now()).is_none());
        assert!(s.lookup(&"a".repeat(63), Instant::now()).is_none());
    }

    #[test]
    fn cookie_parser_is_exact_and_robust() {
        let h = format!("a=1; {COOKIE_NAME}=abc; b=2");
        assert_eq!(parse_cookie(&h, COOKIE_NAME), Some("abc"));
        assert_eq!(parse_cookie("x=1", COOKIE_NAME), None);
        assert_eq!(
            parse_cookie(&format!("x{COOKIE_NAME}=abc"), COOKIE_NAME),
            None
        );
        assert_eq!(
            parse_cookie(&format!("{COOKIE_NAME}x=abc"), COOKIE_NAME),
            None
        );
        assert_eq!(parse_cookie("a=b\r\nc=d", "a"), None);
        assert_eq!(parse_cookie(&"a".repeat(5000), "a"), None);
        assert_eq!(parse_cookie("===;;;===", COOKIE_NAME), None);
    }
}
