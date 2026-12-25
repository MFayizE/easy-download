//! What one transfer has measured about itself, for "Why is this slow?".
//!
//! Workers report what they see anyway: bytes, how long each step made them wait, response
//! latency, refusals and retries. Nothing here touches the network, and nothing here holds a URL,
//! a header or a path.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Seconds of history the shares and the speed are computed from.
pub const WINDOW_SECS: u64 = 5;
const BUCKETS: usize = 8;
/// Weight of a new sample in the running averages.
const ALPHA: f64 = 0.3;
/// After a change of the number of connections the speed settles first, then it is measured. Both
/// fit twice into the 2 s for which the scheduler keeps a number, whatever the phase of its clock.
const SETTLE: Duration = Duration::from_millis(400);
const MEASURE: Duration = Duration::from_millis(900);

/// Time spent and bytes received, summed over the workers of one transfer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    pub bytes: u64,
    /// Waiting for the server or the network.
    pub network: Duration,
    /// Waiting for the shared speed limit.
    pub limit: Duration,
    /// Waiting for the disk (writer queue).
    pub disk: Duration,
}

impl Work {
    fn add(&mut self, other: Self) {
        self.bytes += other.bytes;
        self.network += other.network;
        self.limit += other.limit;
        self.disk += other.disk;
    }

    #[must_use]
    pub fn waited(&self) -> Duration {
        self.network + self.limit + self.disk
    }
}

/// The last refusal with `429` or `503`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Throttle {
    pub status: u16,
    pub at: Instant,
    /// When the transfer asks again.
    pub until: Instant,
}

/// Limits on the number of connections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Connections {
    pub active: u8,
    /// What this transfer may use at most now.
    pub cap: u8,
    /// The cap comes from what the host refused before, not from the user's setting.
    pub cap_learned: bool,
}

/// One consistent reading of a [`TransferMeter`].
#[derive(Debug, Clone, Default)]
pub struct Reading {
    pub age: Duration,
    /// Over the last [`WINDOW_SECS`] full seconds (less for a younger transfer).
    pub recent: Work,
    pub speed_bps: u64,
    pub connections: Connections,
    /// Average speed at each number of connections that was held for a while.
    pub speed_by_connections: BTreeMap<u8, u64>,
    pub latency_ms: Option<(u32, u32)>,
    pub throttle: Option<Throttle>,
    pub retries: u32,
    pub last_retry: Option<Instant>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Bucket {
    second: u64,
    work: Work,
}

#[derive(Debug, Default)]
struct State {
    buckets: [Bucket; BUCKETS],
    connections: Connections,
    /// Bytes of the whole transfer.
    received: u64,
    /// See [`TransferMeter::position`].
    position: Option<u64>,
    /// Since when `connections.active` has not changed.
    steady_since: Option<Instant>,
    /// Start of the measurement for this number of connections, and `received` at that time.
    held: Option<(Instant, u64)>,
    speed_by_connections: BTreeMap<u8, f64>,
    latency_base_ms: f64,
    latency_ewma_ms: f64,
    latency_fresh: bool,
    throttle: Option<Throttle>,
    retries: u32,
    last_retry: Option<Instant>,
}

/// See the [module documentation](self).
#[derive(Debug)]
pub struct TransferMeter {
    started: Instant,
    state: Mutex<State>,
}

impl Default for TransferMeter {
    fn default() -> Self {
        Self::started_at(Instant::now())
    }
}

impl TransferMeter {
    #[must_use]
    pub fn started_at(started: Instant) -> Self {
        Self {
            started,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn second(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.started).as_secs()
    }

    /// Adds what one worker did for one chunk.
    pub fn record(&self, work: Work) {
        self.record_at(work, Instant::now());
    }

    pub fn record_at(&self, work: Work, now: Instant) {
        let second = self.second(now);
        let mut state = self.lock();
        let bucket = &mut state.buckets[index(second)];
        if bucket.second != second {
            *bucket = Bucket {
                second,
                work: Work::default(),
            };
        }
        bucket.work.add(work);
        state.received += work.bytes;
    }

    /// Tells how much of the file is here, with what earlier runs left.
    pub fn set_position(&self, bytes: u64) {
        self.lock().position = Some(bytes);
    }

    /// How much of the file is here, stored safely or not. Until the first
    /// [`set_position`](Self::set_position), what this run received.
    #[must_use]
    pub fn position(&self) -> u64 {
        let state = self.lock();
        state.position.unwrap_or(state.received)
    }

    /// Reports the number of connections; call it about twice a second.
    pub fn connections(&self, connections: Connections) {
        self.connections_at(connections, Instant::now());
    }

    pub fn connections_at(&self, connections: Connections, now: Instant) {
        let mut state = self.lock();
        let changed = state.connections.active != connections.active;
        state.connections = connections;
        let since = state.steady_since.filter(|_| !changed);
        let steady_since = *state.steady_since.insert(since.unwrap_or(now));
        if changed {
            state.held = None;
        }
        if now.saturating_duration_since(steady_since) < SETTLE {
            return;
        }
        let received = state.received;
        let (start, before) = *state.held.get_or_insert((now, received));
        let took = now.saturating_duration_since(start);
        if took < MEASURE {
            return;
        }
        state.held = Some((now, received));
        #[allow(clippy::cast_precision_loss)]
        let sample = (received - before) as f64 / took.as_secs_f64();
        state
            .speed_by_connections
            .entry(connections.active)
            .and_modify(|speed| *speed += ALPHA * (sample - *speed))
            .or_insert(sample);
    }

    /// The time from a request to its response headers on a connection of this transfer.
    pub fn latency(&self, sample: Duration) {
        let ms = sample.as_secs_f64() * 1000.0;
        let mut state = self.lock();
        if state.latency_base_ms <= 0.0 {
            state.latency_base_ms = ms;
            state.latency_ewma_ms = ms;
        } else {
            state.latency_base_ms = state.latency_base_ms.min(ms);
            state.latency_ewma_ms += ALPHA * (ms - state.latency_ewma_ms);
        }
        state.latency_fresh = true;
    }

    /// `(average, best)` latency in ms if a sample arrived since the last call.
    pub fn take_fresh_latency(&self) -> Option<(u32, u32)> {
        let mut state = self.lock();
        std::mem::take(&mut state.latency_fresh)
            .then(|| latency_pair(&state))
            .flatten()
    }

    /// The server answered `429` or `503`; the next request goes out after `wait`.
    pub fn throttled(&self, status: u16, wait: Duration) {
        let at = Instant::now();
        self.lock().throttle = Some(Throttle {
            status,
            at,
            until: at + wait,
        });
    }

    /// A failed request is repeated.
    pub fn retried(&self) {
        let mut state = self.lock();
        state.retries = state.retries.saturating_add(1);
        state.last_retry = Some(Instant::now());
    }

    #[must_use]
    pub fn read(&self) -> Reading {
        self.read_at(Instant::now())
    }

    #[must_use]
    pub fn read_at(&self, now: Instant) -> Reading {
        let second = self.second(now);
        let state = self.lock();
        let mut recent = Work::default();
        for back in 1..=WINDOW_SECS.min(second) {
            recent.add(bucket_of(&state.buckets, second - back));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = |speed: f64| speed as u64;
        Reading {
            age: now.saturating_duration_since(self.started),
            recent,
            speed_bps: recent.bytes / WINDOW_SECS.min(second).max(1),
            connections: state.connections,
            speed_by_connections: state
                .speed_by_connections
                .iter()
                .map(|(n, speed)| (*n, whole(*speed)))
                .collect(),
            latency_ms: latency_pair(&state),
            throttle: state.throttle,
            retries: state.retries,
            last_retry: state.last_retry,
        }
    }
}

fn latency_pair(state: &State) -> Option<(u32, u32)> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = |ms: f64| ms.round().max(1.0) as u32;
    (state.latency_base_ms > 0.0)
        .then(|| (whole(state.latency_ewma_ms), whole(state.latency_base_ms)))
}

#[allow(clippy::cast_possible_truncation)]
fn index(second: u64) -> usize {
    (second % BUCKETS as u64) as usize
}

fn bucket_of(buckets: &[Bucket; BUCKETS], second: u64) -> Work {
    let bucket = buckets[index(second)];
    if bucket.second == second {
        bucket.work
    } else {
        Work::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(bytes: u64) -> Work {
        Work {
            bytes,
            network: Duration::from_millis(1),
            ..Work::default()
        }
    }

    #[test]
    fn the_position_replaces_the_count_of_this_run() {
        let meter = TransferMeter::default();
        meter.record(bytes(10));
        assert_eq!(meter.position(), 10);
        meter.set_position(500);
        meter.record(bytes(10));
        assert_eq!(meter.position(), 500);
    }

    #[test]
    fn the_window_holds_the_last_full_seconds_only() {
        let start = Instant::now();
        let meter = TransferMeter::started_at(start);
        for second in 0..20 {
            meter.record_at(bytes(100 + second), start + Duration::from_secs(second));
        }
        let reading = meter.read_at(start + Duration::from_millis(19_500));
        assert_eq!(reading.recent.bytes, (114..=118).sum::<u64>());
        assert_eq!(reading.speed_bps, 116);
        // Silence empties it again.
        let later = meter.read_at(start + Duration::from_secs(60));
        assert_eq!(later.recent, Work::default());
    }

    #[test]
    fn speed_is_filed_under_a_connection_count_only_when_it_was_held() {
        let start = Instant::now();
        let meter = TransferMeter::started_at(start);
        let at = |ms: u64| start + Duration::from_millis(ms);
        let with = |active| Connections {
            active,
            cap: 4,
            cap_learned: false,
        };
        for half in 0..20u64 {
            let active = if half < 10 { 1 } else { 2 };
            meter.record_at(bytes(500 * u64::from(active)), at(half * 500));
            meter.connections_at(with(active), at(half * 500 + 1));
        }
        let speeds = meter.read_at(at(10_000)).speed_by_connections;
        assert_eq!(
            speeds.into_iter().collect::<Vec<_>>(),
            [(1, 1000), (2, 2000)]
        );
    }

    /// The scheduler keeps a number of connections for 2 s and looks every 500 ms, at a moment
    /// that has nothing to do with the start of the transfer.
    #[test]
    fn every_step_of_the_ramp_is_measured_in_any_phase() {
        let start = Instant::now();
        for phase in (0..1000).step_by(50) {
            let meter = TransferMeter::started_at(start);
            for ms in (0..8000u64).step_by(50) {
                let active = u8::try_from(2 + ms / 2000).expect("small").min(4);
                let now = start + Duration::from_millis(phase + ms);
                meter.record_at(bytes(50 * u64::from(active)), now);
                if ms % 500 == 0 {
                    meter.connections_at(
                        Connections {
                            active,
                            cap: 4,
                            cap_learned: false,
                        },
                        now,
                    );
                }
            }
            let speeds = meter.read_at(start + Duration::from_secs(9));
            assert_eq!(
                speeds.speed_by_connections.into_iter().collect::<Vec<_>>(),
                [(2, 2000), (3, 3000), (4, 4000)],
                "phase {phase} ms"
            );
        }
    }

    #[test]
    fn latency_is_fresh_once() {
        let meter = TransferMeter::default();
        assert_eq!(meter.take_fresh_latency(), None);
        meter.latency(Duration::from_millis(20));
        meter.latency(Duration::from_millis(120));
        assert_eq!(meter.take_fresh_latency(), Some((50, 20)));
        assert_eq!(meter.take_fresh_latency(), None);
        assert_eq!(meter.read().latency_ms, Some((50, 20)));
    }
}
