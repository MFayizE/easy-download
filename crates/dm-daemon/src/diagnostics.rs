//! "Why is this slow?": names one cause for the speed of a download, or says that it cannot.
//!
//! Everything here is arithmetic on what the transfer measured about itself (see
//! [`dm_net::meter`]). Nothing is sent, and the result holds numbers only.

use std::time::{Duration, Instant};

use dm_net::meter::{Reading, Work};
use dm_protocol::v1::{
    DownloadDiagnostics, DownloadState, SlowAction, SlowCause, SlowEvidence, ThrottleReason,
};

use crate::governor::EffectiveLimit;

/// A younger transfer has not measured enough.
const MIN_AGE: Duration = Duration::from_secs(5);
/// The winning cause needs this score, and this lead over the next one.
const MIN_SCORE: u8 = 50;
const MIN_LEAD: u8 = 15;
/// A refusal or a retry explains the speed for this long after it happened.
const RECENT: Duration = Duration::from_secs(10);
/// 40 Mbit/s. Above it, and with nothing found that holds it back, a transfer is not slow.
const NOT_SLOW_BPS: u64 = 5_000_000;
/// Fewer sources than this keep a swarm from being fast.
const FEW_PEERS: u32 = 3;

/// What is known about one running download.
#[derive(Debug, Clone)]
pub struct Observation {
    /// `None` for transfers that measure nothing themselves.
    pub reading: Option<Reading>,
    pub limit: EffectiveLimit,
    /// Sources of a BitTorrent download.
    pub peers: Option<u32>,
}

/// The answer for a download that is paused because the connection is metered.
#[must_use]
pub fn metered_pause(id: String, state: DownloadState) -> DownloadDiagnostics {
    DownloadDiagnostics {
        id,
        state,
        cause: SlowCause::MeteredPaused,
        action: Some(SlowAction::ResumeAnyway),
        evidence: SlowEvidence::default(),
    }
}

/// The answer for a download that is not transferring.
#[must_use]
pub fn nothing_to_measure(id: String, state: DownloadState) -> DownloadDiagnostics {
    DownloadDiagnostics {
        id,
        state,
        cause: SlowCause::Unknown,
        action: None,
        evidence: SlowEvidence::default(),
    }
}

/// The answer for a running download.
#[must_use]
pub fn diagnose(
    id: String,
    state: DownloadState,
    seen: &Observation,
    now: Instant,
) -> DownloadDiagnostics {
    let cause = primary_cause(seen, now);
    DownloadDiagnostics {
        id,
        state,
        cause,
        action: action_for(cause),
        evidence: evidence(seen, now),
    }
}

fn action_for(cause: SlowCause) -> Option<SlowAction> {
    match cause {
        SlowCause::UserSpeedLimit => Some(SlowAction::ChangeSpeedLimit),
        SlowCause::ScheduleSpeedLimit | SlowCause::RttBufferbloat => {
            Some(SlowAction::ChangeSchedule)
        }
        SlowCause::ServerThrottling => Some(SlowAction::WaitForServer),
        SlowCause::DiskBackpressure => Some(SlowAction::UseFasterDisk),
        SlowCause::MeteredPaused => Some(SlowAction::ResumeAnyway),
        SlowCause::ServerPerConnCap
        | SlowCause::Retries
        | SlowCause::LowPeerCount
        | SlowCause::NotSlow
        | SlowCause::Unknown => None,
    }
}

/// The share of `part` in `whole`, in percent.
fn percent(part: Duration, whole: Duration) -> u8 {
    part.as_micros()
        .saturating_mul(100)
        .checked_div(whole.as_micros())
        .map_or(0, |p| u8::try_from(p).unwrap_or(100))
}

struct Shares {
    network: u8,
    limit: u8,
    disk: u8,
}

fn shares(work: &Work) -> Option<Shares> {
    let whole = work.waited();
    (!whole.is_zero()).then(|| Shares {
        network: percent(work.network, whole),
        limit: percent(work.limit, whole),
        disk: percent(work.disk, whole),
    })
}

fn primary_cause(seen: &Observation, now: Instant) -> SlowCause {
    if seen.reading.as_ref().is_some_and(|r| r.age < MIN_AGE) {
        return SlowCause::Unknown;
    }
    let mut scores = scores(seen, now);
    scores.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    let next = scores.get(1).map_or(0, |(_, score)| *score);
    match scores.first() {
        Some((cause, score)) if *score >= MIN_SCORE && score - next >= MIN_LEAD => *cause,
        _ => SlowCause::Unknown,
    }
}

fn scores(seen: &Observation, now: Instant) -> Vec<(SlowCause, u8)> {
    let mut scores = Vec::new();
    if let Some(peers) = seen.peers {
        scores.push((
            SlowCause::LowPeerCount,
            if peers < FEW_PEERS { 80 } else { 0 },
        ));
    }
    let Some(reading) = &seen.reading else {
        return scores;
    };
    let limited_by = match seen.limit.reason {
        ThrottleReason::Manual => Some(SlowCause::UserSpeedLimit),
        ThrottleReason::Schedule => Some(SlowCause::ScheduleSpeedLimit),
        ThrottleReason::RttBufferbloat => Some(SlowCause::RttBufferbloat),
        ThrottleReason::None => None,
    };
    if let Some(cause) = limited_by
        && seen.limit.max_bps == Some(0)
    {
        // Nothing may pass, so nothing is measured either.
        scores.push((cause, 100));
        return scores;
    }
    if let Some(throttle) = reading.throttle {
        let score = if throttle.until > now {
            100
        } else if now.saturating_duration_since(throttle.at) < RECENT {
            70
        } else {
            0
        };
        scores.push((SlowCause::ServerThrottling, score));
    }
    if reading
        .last_retry
        .is_some_and(|at| now.saturating_duration_since(at) < RECENT)
    {
        let score = reading.retries.saturating_mul(30).min(95);
        scores.push((SlowCause::Retries, u8::try_from(score).unwrap_or(95)));
    }
    let Some(shares) = shares(&reading.recent) else {
        return scores;
    };
    if let Some(cause) = limited_by {
        scores.push((cause, shares.limit));
    }
    let network = if capped_per_connection(reading) {
        Some(SlowCause::ServerPerConnCap)
    } else if reading.speed_bps >= NOT_SLOW_BPS {
        Some(SlowCause::NotSlow)
    } else {
        None
    };
    if let Some(cause) = network {
        scores.push((cause, shares.network));
    }
    // The network has a share even when its cause is not known yet. The disk is not to blame while
    // both take about the same time.
    if network.is_some() || shares.disk >= shares.network.saturating_add(MIN_LEAD) {
        scores.push((SlowCause::DiskBackpressure, shares.disk));
    }
    scores
}

/// The transfer has all the connections it may have, and its speed grew in step with their number.
/// On a connection shared by everything the user does, more of them would have brought little.
fn capped_per_connection(reading: &Reading) -> bool {
    let speeds = &reading.speed_by_connections;
    let (Some((&few, &slow)), Some((&many, &fast))) = (
        speeds.iter().find(|(n, _)| **n > 0),
        speeds.last_key_value(),
    ) else {
        return false;
    };
    let linear = slow.saturating_mul(u64::from(many)) / u64::from(few);
    many > few
        && slow > 0
        && reading.connections.active >= reading.connections.cap
        && reading.connections.active == many
        && (linear * 8 / 10..=linear * 12 / 10).contains(&fast)
}

fn evidence(seen: &Observation, now: Instant) -> SlowEvidence {
    let mut found = SlowEvidence {
        limit_bps: seen.limit.max_bps,
        peers: seen.peers,
        ..SlowEvidence::default()
    };
    let Some(reading) = &seen.reading else {
        return found;
    };
    if let Some(shares) = shares(&reading.recent) {
        found.speed_bps = Some(reading.speed_bps);
        found.network_wait_pct = Some(shares.network);
        found.limit_wait_pct = Some(shares.limit);
        found.disk_wait_pct = Some(shares.disk);
    }
    let connections = reading.connections;
    if connections.active > 0 {
        found.connections = Some(connections.active);
        found.max_connections = Some(connections.cap);
        found.bps_per_connection = Some(reading.speed_bps / u64::from(connections.active));
    }
    if let Some((average, best)) = reading.latency_ms {
        found.latency_ms = Some(average);
        found.best_latency_ms = Some(best);
    }
    if let Some(throttle) = reading.throttle {
        found.http_status = Some(throttle.status);
        let left = throttle.until.saturating_duration_since(now);
        found.retry_in_secs = (!left.is_zero())
            .then(|| left.as_millis().div_ceil(1000))
            .and_then(|s| u64::try_from(s).ok());
    }
    if reading.retries > 0 {
        found.retries = Some(reading.retries);
    }
    found
}

#[cfg(test)]
mod tests {
    use dm_net::meter::{Connections, Throttle};

    use super::*;

    const FREE: EffectiveLimit = EffectiveLimit {
        max_bps: None,
        paused: false,
        reason: ThrottleReason::None,
    };

    fn work(network: u64, limit: u64, disk: u64) -> Work {
        Work {
            bytes: 1,
            network: Duration::from_millis(network),
            limit: Duration::from_millis(limit),
            disk: Duration::from_millis(disk),
        }
    }

    fn reading(recent: Work) -> Reading {
        Reading {
            age: Duration::from_secs(30),
            recent,
            speed_bps: 1_000_000,
            ..Reading::default()
        }
    }

    fn cause(reading: Reading, limit: EffectiveLimit) -> SlowCause {
        let seen = Observation {
            reading: Some(reading),
            limit,
            peers: None,
        };
        primary_cause(&seen, Instant::now())
    }

    fn capped(reason: ThrottleReason) -> EffectiveLimit {
        EffectiveLimit {
            max_bps: Some(1_000_000),
            paused: false,
            reason,
        }
    }

    #[test]
    fn each_kind_of_limit_is_named_by_its_origin() {
        for (reason, expected) in [
            (ThrottleReason::Manual, SlowCause::UserSpeedLimit),
            (ThrottleReason::Schedule, SlowCause::ScheduleSpeedLimit),
            (ThrottleReason::RttBufferbloat, SlowCause::RttBufferbloat),
        ] {
            assert_eq!(cause(reading(work(10, 85, 5)), capped(reason)), expected);
            // The limit exists, but the server is slower than it.
            assert_eq!(
                cause(reading(work(95, 0, 5)), capped(reason)),
                SlowCause::Unknown
            );
        }
    }

    #[test]
    fn a_schedule_that_holds_everything_needs_no_measurement() {
        let hold = EffectiveLimit {
            max_bps: Some(0),
            paused: true,
            reason: ThrottleReason::Schedule,
        };
        assert_eq!(
            cause(reading(Work::default()), hold),
            SlowCause::ScheduleSpeedLimit
        );
    }

    #[test]
    fn the_disk_is_named_when_workers_wait_for_it() {
        assert_eq!(
            cause(reading(work(20, 0, 80)), FREE),
            SlowCause::DiskBackpressure
        );
    }

    #[test]
    fn a_server_that_refuses_is_named_with_the_remaining_delay() {
        let now = Instant::now();
        let mut seen = Observation {
            reading: Some(Reading {
                throttle: Some(Throttle {
                    status: 503,
                    at: now,
                    until: now + Duration::from_millis(29_500),
                }),
                ..reading(Work::default())
            }),
            limit: FREE,
            peers: None,
        };
        let found = diagnose("x".to_owned(), DownloadState::Running, &seen, now);
        assert_eq!(found.cause, SlowCause::ServerThrottling);
        assert_eq!(found.evidence.http_status, Some(503));
        assert_eq!(found.evidence.retry_in_secs, Some(30));
        // Long over: it explains nothing any more.
        seen.reading.as_mut().expect("reading").recent = work(100, 0, 0);
        let later = diagnose(
            "x".to_owned(),
            DownloadState::Running,
            &seen,
            now + Duration::from_secs(120),
        );
        assert_eq!(later.cause, SlowCause::Unknown);
        assert_eq!(later.evidence.retry_in_secs, None);
    }

    fn at_the_cap(speeds: &[(u8, u64)]) -> Reading {
        let (active, speed_bps) = *speeds.last().expect("a speed");
        Reading {
            speed_bps,
            speed_by_connections: speeds.iter().copied().collect(),
            connections: Connections {
                active,
                cap: active,
                cap_learned: false,
            },
            ..reading(work(100, 0, 0))
        }
    }

    #[test]
    fn a_per_connection_cap_shows_as_speed_in_step_with_connections() {
        let linear = at_the_cap(&[(2, 1_000), (3, 1_500), (4, 2_000)]);
        assert_eq!(cause(linear.clone(), FREE), SlowCause::ServerPerConnCap);
        // More connections could still be opened.
        let mut growing = linear;
        growing.connections.cap = 8;
        assert_eq!(cause(growing, FREE), SlowCause::Unknown);
        // More connections brought nothing: the line is full.
        assert_eq!(
            cause(at_the_cap(&[(2, 1_000), (4, 1_050)]), FREE),
            SlowCause::Unknown
        );
        assert_eq!(cause(at_the_cap(&[(4, 1_000)]), FREE), SlowCause::Unknown);
    }

    #[test]
    fn repeated_failures_and_few_peers_are_named() {
        let mut flaky = reading(work(100, 0, 0));
        flaky.last_retry = Some(Instant::now());
        flaky.retries = 1;
        assert_eq!(cause(flaky.clone(), FREE), SlowCause::Unknown);
        flaky.retries = 3;
        assert_eq!(cause(flaky, FREE), SlowCause::Retries);

        let swarm = |peers| Observation {
            reading: None,
            limit: FREE,
            peers: Some(peers),
        };
        let now = Instant::now();
        assert_eq!(primary_cause(&swarm(1), now), SlowCause::LowPeerCount);
        assert_eq!(primary_cause(&swarm(20), now), SlowCause::Unknown);
    }

    #[test]
    fn the_disk_is_blamed_only_when_it_takes_clearly_more_than_the_network() {
        // Measured on a busy build server with a limited connection and three of four connections.
        assert_eq!(cause(reading(work(44, 0, 55)), FREE), SlowCause::Unknown);
        assert_eq!(
            cause(reading(work(30, 0, 70)), FREE),
            SlowCause::DiskBackpressure
        );
    }

    #[test]
    fn fast_is_not_slow() {
        let mut fast = reading(work(100, 0, 0));
        fast.speed_bps = 50_000_000;
        assert_eq!(cause(fast, FREE), SlowCause::NotSlow);
    }

    #[test]
    fn a_young_transfer_and_a_tie_are_unknown() {
        let mut young = reading(work(5, 95, 0));
        young.age = Duration::from_millis(4_900);
        assert_eq!(
            cause(young, capped(ThrottleReason::Manual)),
            SlowCause::Unknown
        );
        let tie = reading(work(0, 52, 48));
        assert_eq!(
            cause(tie, capped(ThrottleReason::Manual)),
            SlowCause::Unknown
        );
        assert_eq!(cause(reading(Work::default()), FREE), SlowCause::Unknown);
    }
}
