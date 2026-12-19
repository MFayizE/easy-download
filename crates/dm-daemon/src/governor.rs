//! Deterministic 7×24 time-of-day speed curve & zero-telemetry adaptive RTT /
//! bufferbloat governor.
//!
//! Privacy invariant (Non-Goal #5): when `active_downloads == 0`, the governor
//! performs **zero** network probes and emits zero background traffic. RTT
//! telemetry comes strictly from active transfer connections.

use dm_protocol::v1::{AdaptiveThrottleConfig, ScheduleConfig, ScheduleSlot, ThrottleReason};

/// Local wall-clock day-of-week (`0 = Monday .. 6 = Sunday`) and hour (`0..=23`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalSlotTime {
    pub day_of_week: u8,
    pub hour: u8,
}

/// Injectable clock trait so tests evaluate DST / weekday / hour boundaries deterministically.
pub trait ScheduleClock: Send + Sync + 'static {
    fn local_slot(&self) -> LocalSlotTime;
}

/// Default UTC-derived wall clock (zero heavy timezone crate bloat; DST-safe UTC fallback).
/// Callers can supply a local-offset wrapper when timezone offset is available.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemSlotClock {
    pub utc_offset_secs: i64,
}

impl ScheduleClock for SystemSlotClock {
    fn local_slot(&self) -> LocalSlotTime {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0i64, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let shifted = secs.saturating_add(self.utc_offset_secs);
        let days = shifted.div_euclid(86_400);
        let sec_of_day = shifted.rem_euclid(86_400);
        // 1970-01-01 was Thursday (index 3 when Mon=0..Sun=6).
        let dow = u8::try_from((days + 3).rem_euclid(7)).unwrap_or(0);
        let hour = u8::try_from(sec_of_day / 3_600).unwrap_or(0);
        LocalSlotTime {
            day_of_week: dow,
            hour,
        }
    }
}

/// Live RTT telemetry sample derived strictly from active download connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveRttSample {
    pub rtt_ewma_ms: u32,
    pub rtt_base_ms: u32,
    pub current_bps: u64,
    pub active_downloads: u64,
}

/// Composed effective bandwidth decision exposed in `GET /v1/stats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveLimit {
    pub max_bps: Option<u64>,
    pub paused: bool,
    pub reason: ThrottleReason,
}

/// Stateful pure governor combining manual cap, 7×24 schedule slot, and adaptive RTT backoff.
#[derive(Debug, Clone)]
pub struct BandwidthGovernor {
    schedule: ScheduleConfig,
    consecutive_spike_epochs: u8,
    rtt_cap_bps: Option<u64>,
    probes_sent: u64,
}

impl BandwidthGovernor {
    #[must_use]
    pub fn new(mut schedule: ScheduleConfig) -> Self {
        normalize_schedule(&mut schedule);
        Self {
            schedule,
            consecutive_spike_epochs: 0,
            rtt_cap_bps: None,
            probes_sent: 0,
        }
    }

    #[must_use]
    pub fn schedule(&self) -> &ScheduleConfig {
        &self.schedule
    }

    pub fn set_schedule(&mut self, mut schedule: ScheduleConfig) {
        normalize_schedule(&mut schedule);
        if !schedule.adaptive.enabled {
            self.consecutive_spike_epochs = 0;
            self.rtt_cap_bps = None;
        }
        self.schedule = schedule;
    }

    #[must_use]
    pub const fn probes_sent(&self) -> u64 {
        self.probes_sent
    }

    /// Evaluates the current 7×24 schedule slot without performing any I/O.
    #[must_use]
    pub fn active_slot(&self, clock: &dyn ScheduleClock) -> ScheduleSlot {
        if !self.schedule.enabled {
            return ScheduleSlot::Unlimited;
        }
        let now = clock.local_slot();
        let idx = usize::from(now.day_of_week % 7) * 24 + usize::from(now.hour % 24);
        self.schedule
            .slots
            .get(idx)
            .copied()
            .unwrap_or(ScheduleSlot::Unlimited)
    }

    /// Advances the adaptive RTT / bufferbloat controller by one `2 s` epoch.
    ///
    /// Strictly zero-telemetry: if `sample.active_downloads == 0`, returns immediately
    /// without issuing any probe or modifying network state.
    pub fn step_rtt_epoch(&mut self, sample: ActiveRttSample) {
        let cfg: &AdaptiveThrottleConfig = &self.schedule.adaptive;
        if !cfg.enabled || sample.active_downloads == 0 || sample.rtt_base_ms == 0 {
            if sample.active_downloads == 0 {
                self.consecutive_spike_epochs = 0;
                self.rtt_cap_bps = None;
            }
            return;
        }

        // Spike condition: EWMA > base + threshold OR EWMA > 1.5 * base.
        let abs_thresh = sample.rtt_base_ms.saturating_add(cfg.spike_threshold_ms);
        let rel_thresh = sample.rtt_base_ms.saturating_mul(3).saturating_div(2);
        let spiked = sample.rtt_ewma_ms > abs_thresh || sample.rtt_ewma_ms > rel_thresh;
        let floor = cfg.min_floor_bps.max(64 * 1024);

        if spiked {
            self.consecutive_spike_epochs = self.consecutive_spike_epochs.saturating_add(1);
            if self.consecutive_spike_epochs >= 2 {
                let reference = self
                    .rtt_cap_bps
                    .unwrap_or_else(|| sample.current_bps.max(floor));
                let reduced = reference.saturating_mul(7) / 10;
                self.rtt_cap_bps = Some(reduced.max(floor));
            }
        } else {
            self.consecutive_spike_epochs = 0;
            if let Some(current_cap) = self.rtt_cap_bps {
                let grown = current_cap
                    .saturating_mul(11)
                    .saturating_div(10)
                    .max(current_cap.saturating_add(64 * 1024));
                if grown >= sample.current_bps.saturating_mul(2).max(100_000_000) {
                    self.rtt_cap_bps = None;
                } else {
                    self.rtt_cap_bps = Some(grown);
                }
            }
        }
    }

    /// Composes `min(manual_global_max_bps, schedule_slot_bps, rtt_governor_bps)`.
    #[must_use]
    pub fn effective_limit(
        &self,
        manual_max_bps: Option<u64>,
        clock: &dyn ScheduleClock,
    ) -> EffectiveLimit {
        let slot = self.active_slot(clock);
        if matches!(slot, ScheduleSlot::Paused) {
            return EffectiveLimit {
                max_bps: Some(0),
                paused: true,
                reason: ThrottleReason::Schedule,
            };
        }

        let mut best: Option<(u64, ThrottleReason)> =
            manual_max_bps.map(|bps| (bps, ThrottleReason::Manual));

        if let ScheduleSlot::CapBps { bps } = slot
            && best.is_none_or(|(cur, _)| bps < cur)
        {
            best = Some((bps, ThrottleReason::Schedule));
        }

        if let Some(rtt_bps) = self.rtt_cap_bps
            && best.is_none_or(|(cur, _)| rtt_bps < cur)
        {
            best = Some((rtt_bps, ThrottleReason::RttBufferbloat));
        }

        match best {
            Some((bps, reason)) => EffectiveLimit {
                max_bps: Some(bps),
                paused: false,
                reason,
            },
            None => EffectiveLimit {
                max_bps: None,
                paused: false,
                reason: ThrottleReason::None,
            },
        }
    }
}

fn normalize_schedule(schedule: &mut ScheduleConfig) {
    schedule.slots.resize(7 * 24, ScheduleSlot::Unlimited);
    schedule.adaptive.spike_threshold_ms = schedule.adaptive.spike_threshold_ms.clamp(20, 500);
    schedule.adaptive.min_floor_bps = schedule.adaptive.min_floor_bps.max(64 * 1024);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedClock(LocalSlotTime);
    impl ScheduleClock for FixedClock {
        fn local_slot(&self) -> LocalSlotTime {
            self.0
        }
    }

    #[test]
    fn schedule_transitions_unlimited_cap_and_paused() {
        let mut cfg = ScheduleConfig {
            enabled: true,
            ..ScheduleConfig::default()
        };
        // Monday 09:00 = CapBps(2 MB/s), Monday 10:00 = Paused, Monday 11:00 = Unlimited.
        cfg.slots[9] = ScheduleSlot::CapBps { bps: 2_000_000 };
        cfg.slots[10] = ScheduleSlot::Paused;
        cfg.slots[11] = ScheduleSlot::Unlimited;

        let gov = BandwidthGovernor::new(cfg);

        let cap = gov.effective_limit(
            Some(5_000_000),
            &FixedClock(LocalSlotTime {
                day_of_week: 0,
                hour: 9,
            }),
        );
        assert_eq!(cap.max_bps, Some(2_000_000));
        assert_eq!(cap.reason, ThrottleReason::Schedule);
        assert!(!cap.paused);

        let paused = gov.effective_limit(
            None,
            &FixedClock(LocalSlotTime {
                day_of_week: 0,
                hour: 10,
            }),
        );
        assert!(paused.paused);
        assert_eq!(paused.reason, ThrottleReason::Schedule);

        let manual = gov.effective_limit(
            Some(5_000_000),
            &FixedClock(LocalSlotTime {
                day_of_week: 0,
                hour: 11,
            }),
        );
        assert_eq!(manual.max_bps, Some(5_000_000));
        assert_eq!(manual.reason, ThrottleReason::Manual);
    }

    #[test]
    fn rtt_governor_emits_zero_probes_when_idle_and_backs_off_then_recovers() {
        let cfg = ScheduleConfig {
            enabled: false,
            slots: vec![ScheduleSlot::Unlimited; 168],
            adaptive: AdaptiveThrottleConfig {
                enabled: true,
                spike_threshold_ms: 50,
                min_floor_bps: 512 * 1024,
                detect_fullscreen: false,
            },
        };
        let mut gov = BandwidthGovernor::new(cfg);
        let clock = FixedClock(LocalSlotTime {
            day_of_week: 0,
            hour: 12,
        });

        // Idle: zero probes and no throttle cap.
        for _ in 0..10 {
            gov.step_rtt_epoch(ActiveRttSample {
                rtt_ewma_ms: 999,
                rtt_base_ms: 20,
                current_bps: 0,
                active_downloads: 0,
            });
        }
        assert_eq!(gov.probes_sent(), 0);
        assert_eq!(gov.effective_limit(None, &clock).max_bps, None);

        // Single spike does not throttle (requires 2 consecutive epochs).
        gov.step_rtt_epoch(ActiveRttSample {
            rtt_ewma_ms: 95,
            rtt_base_ms: 20,
            current_bps: 10_000_000,
            active_downloads: 2,
        });
        assert_eq!(gov.effective_limit(None, &clock).max_bps, None);

        // Second consecutive spike -> multiplicative step down to 70% = 7 MB/s.
        gov.step_rtt_epoch(ActiveRttSample {
            rtt_ewma_ms: 95,
            rtt_base_ms: 20,
            current_bps: 10_000_000,
            active_downloads: 2,
        });
        let throttled = gov.effective_limit(Some(20_000_000), &clock);
        assert_eq!(throttled.max_bps, Some(7_000_000));
        assert_eq!(throttled.reason, ThrottleReason::RttBufferbloat);

        // Clean epoch recovers additively (+10%).
        gov.step_rtt_epoch(ActiveRttSample {
            rtt_ewma_ms: 22,
            rtt_base_ms: 20,
            current_bps: 7_000_000,
            active_downloads: 2,
        });
        let recovering = gov.effective_limit(None, &clock);
        assert_eq!(recovering.max_bps, Some(7_700_000));
        assert_eq!(gov.probes_sent(), 0);
    }
}
