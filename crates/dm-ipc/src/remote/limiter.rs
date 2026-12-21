//! Per-IP authentication-failure bucket with exponential lockout (OQ-6.15).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Failures allowed per window before the first lockout.
pub const BURST: u32 = 10;
/// Rolling failure window.
pub const WINDOW: Duration = Duration::from_secs(60);
/// First lockout duration; doubles per consecutive lockout.
pub const BASE_LOCKOUT: Duration = Duration::from_secs(60);
/// Lockout cap.
pub const MAX_LOCKOUT: Duration = Duration::from_mins(15);
/// Hard cap on tracked IPs (oldest entries are evicted).
const MAX_TRACKED: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct Entry {
    window_start: Instant,
    failures: u32,
    level: u32,
    locked_until: Option<Instant>,
    last_activity: Instant,
}

/// Thread-safe failure limiter. All methods take `now` so tests are deterministic.
#[derive(Debug, Default)]
pub struct FailureLimiter {
    inner: Mutex<HashMap<IpAddr, Entry>>,
}

impl FailureLimiter {
    /// `Err(retry_after_secs)` while `ip` is locked out.
    pub fn check(&self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        let Ok(map) = self.inner.lock() else {
            return Ok(());
        };
        if let Some(until) = map.get(&ip).and_then(|e| e.locked_until)
            && until > now
        {
            return Err((until - now).as_secs().max(1));
        }
        Ok(())
    }

    /// Records one failed authentication attempt; may start (or extend) a lockout.
    pub fn record_failure(&self, ip: IpAddr, now: Instant) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        if map.len() >= MAX_TRACKED && !map.contains_key(&ip) {
            map.retain(|_, e| {
                e.locked_until.is_some_and(|u| u > now)
                    || now.duration_since(e.last_activity) < WINDOW
            });
            if map.len() >= MAX_TRACKED
                && let Some(oldest) = map
                    .iter()
                    .min_by_key(|(_, e)| e.last_activity)
                    .map(|(k, _)| *k)
            {
                map.remove(&oldest);
            }
        }
        let e = map.entry(ip).or_insert(Entry {
            window_start: now,
            failures: 0,
            level: 0,
            locked_until: None,
            last_activity: now,
        });
        e.last_activity = now;
        // A quiet period of a full MAX_LOCKOUT after the last lockout forgets the escalation level.
        if let Some(until) = e.locked_until
            && now >= until + MAX_LOCKOUT
        {
            e.level = 0;
            e.locked_until = None;
        }
        if now.duration_since(e.window_start) >= WINDOW {
            e.window_start = now;
            e.failures = 0;
        }
        e.failures += 1;
        if e.failures > BURST {
            e.level = e.level.saturating_add(1);
            let secs = BASE_LOCKOUT
                .as_secs()
                .saturating_mul(1u64 << (e.level - 1).min(10))
                .min(MAX_LOCKOUT.as_secs());
            e.locked_until = Some(now + Duration::from_secs(secs));
            e.failures = 0;
            e.window_start = now;
        }
    }

    /// Clears the failure counter after a successful authentication.
    pub fn record_success(&self, ip: IpAddr) {
        if let Ok(mut map) = self.inner.lock()
            && let Some(e) = map.get_mut(&ip)
            && e.locked_until.is_none()
        {
            e.failures = 0;
            e.level = 0;
        }
    }

    /// Number of tracked IPs (tests / metrics).
    pub fn tracked(&self) -> usize {
        self.inner.lock().map_or(0, |m| m.len())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, n])
    }

    #[test]
    fn burst_then_lockout_with_retry_after() {
        let l = FailureLimiter::default();
        let t0 = Instant::now();
        for _ in 0..BURST {
            assert!(l.check(ip(1), t0).is_ok());
            l.record_failure(ip(1), t0);
        }
        assert!(
            l.check(ip(1), t0).is_ok(),
            "exactly BURST failures are tolerated"
        );
        l.record_failure(ip(1), t0);
        let retry = l.check(ip(1), t0).unwrap_err();
        assert!((59..=60).contains(&retry), "{retry}");
        assert!(l.check(ip(2), t0).is_ok(), "other IPs unaffected");
        assert!(l.check(ip(1), t0 + Duration::from_secs(61)).is_ok());
    }

    #[test]
    fn lockout_doubles_up_to_the_cap() {
        let l = FailureLimiter::default();
        let mut now = Instant::now();
        let mut expected = 60u64;
        for _ in 0..8 {
            for _ in 0..=BURST {
                l.record_failure(ip(3), now);
            }
            let retry = l.check(ip(3), now).unwrap_err();
            assert!(
                retry <= expected && retry + 1 >= expected,
                "{retry} vs {expected}"
            );
            now += Duration::from_secs(expected + 1);
            expected = (expected * 2).min(900);
        }
    }

    #[test]
    fn window_expiry_resets_counter_and_success_clears() {
        let l = FailureLimiter::default();
        let t0 = Instant::now();
        for _ in 0..BURST {
            l.record_failure(ip(4), t0);
        }
        l.record_failure(ip(4), t0 + WINDOW + Duration::from_secs(1));
        assert!(l.check(ip(4), t0 + WINDOW + Duration::from_secs(1)).is_ok());
        l.record_success(ip(4));
        for _ in 0..BURST {
            l.record_failure(ip(4), t0 + WINDOW + Duration::from_secs(2));
        }
        assert!(l.check(ip(4), t0 + WINDOW + Duration::from_secs(2)).is_ok());
    }

    #[test]
    fn tracked_table_is_bounded() {
        let l = FailureLimiter::default();
        let now = Instant::now();
        for i in 0..(MAX_TRACKED + 50) {
            let a = u8::try_from(i % 250).unwrap();
            let b = u8::try_from((i / 250) % 250).unwrap();
            l.record_failure(IpAddr::from([172, 16, b, a]), now);
        }
        assert!(l.tracked() <= MAX_TRACKED);
    }
}
