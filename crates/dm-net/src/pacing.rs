//! One speed limit shared by every transfer of the daemon.
//!
//! Workers call [`BandwidthPacer::take`] for each chunk they have received and before they read
//! the next one, so the wait turns into ordinary TCP / QUIC backpressure. Waiters are served in
//! order, one of them sleeps on a timer and the rest on a lock: nothing spins. A change of the
//! limit wakes the sleeper at once. Without a limit, `take` is one atomic load.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use tokio::sync::{Mutex, watch};
use tokio::time::Instant;

const UNLIMITED: u64 = u64::MAX;
/// How far behind schedule a transfer may catch up. It absorbs timer granularity.
const BURST: Duration = Duration::from_millis(100);
const NANOS_PER_SEC: u128 = 1_000_000_000;

/// When the next chunk may pass, as computed at `bps`.
#[derive(Debug, Clone, Copy)]
struct Schedule {
    next: Instant,
    bps: u64,
}

/// See the [module documentation](self).
#[derive(Debug)]
pub struct BandwidthPacer {
    fast: AtomicU64,
    limit: watch::Sender<u64>,
    schedule: StdMutex<Option<Schedule>>,
    /// Held by the one waiter that watches the clock. The lock is fair, so this is the queue.
    turn: Mutex<()>,
    /// What passes here has to pass this one, too.
    outer: Option<Arc<BandwidthPacer>>,
}

impl Default for BandwidthPacer {
    fn default() -> Self {
        Self {
            fast: AtomicU64::new(UNLIMITED),
            limit: watch::Sender::new(UNLIMITED),
            schedule: StdMutex::new(None),
            turn: Mutex::new(()),
            outer: None,
        }
    }
}

impl BandwidthPacer {
    /// A limit for some of the transfers that share `outer`. The lower one of the two counts.
    #[must_use]
    pub fn within(outer: Arc<BandwidthPacer>) -> Self {
        Self {
            outer: Some(outer),
            ..Self::default()
        }
    }

    /// Bytes per second for all transfers together; `None` is no limit, `Some(0)` holds them.
    pub fn set_limit(&self, bps: Option<u64>) {
        let bps = bps.unwrap_or(UNLIMITED);
        if self.fast.swap(bps, Ordering::AcqRel) != bps {
            self.limit.send_replace(bps);
        }
    }

    #[must_use]
    pub fn limit(&self) -> Option<u64> {
        let own = Some(self.fast.load(Ordering::Acquire)).filter(|bps| *bps != UNLIMITED);
        let outer = self.outer.as_ref().and_then(|outer| outer.limit());
        own.into_iter().chain(outer).min()
    }

    /// `true` while no byte may pass.
    #[must_use]
    pub fn is_on_hold(&self) -> bool {
        self.limit() == Some(0)
    }

    /// Waits until transfers may run at all, however slowly.
    pub async fn wait_while_on_hold(&self) {
        let mut next = Some(self);
        while let Some(pacer) = next {
            // The sender lives in `pacer`, so this cannot fail.
            let _ = pacer.limit.subscribe().wait_for(|bps| *bps != 0).await;
            next = pacer.outer.as_deref();
        }
    }

    /// Accounts for `bytes` just received and waits until they fit the limit. Returns the time
    /// waited. Dropping the future gives up the place in the queue without accounting anything.
    pub async fn take(&self, bytes: usize) -> Duration {
        let mut waited = Duration::ZERO;
        let mut next = Some(self);
        while let Some(pacer) = next {
            waited += pacer.take_here(bytes).await;
            next = pacer.outer.as_deref();
        }
        waited
    }

    async fn take_here(&self, bytes: usize) -> Duration {
        if self.fast.load(Ordering::Acquire) == UNLIMITED {
            return Duration::ZERO;
        }
        let started = Instant::now();
        let mut limit = self.limit.subscribe();
        let _turn = self.turn.lock().await;
        loop {
            let bps = *limit.borrow_and_update();
            let wait = match bps {
                UNLIMITED => {
                    self.with_schedule(|schedule| *schedule = None);
                    break;
                }
                0 => None,
                _ => match self.claim(bytes, bps) {
                    None => break,
                    wait => wait,
                },
            };
            tokio::select! {
                () = sleep_or_forever(wait) => {}
                _ = limit.changed() => {}
            }
        }
        started.elapsed()
    }

    fn with_schedule<T>(&self, change: impl FnOnce(&mut Option<Schedule>) -> T) -> T {
        change(
            &mut self
                .schedule
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Lets `bytes` pass now (`None`), or says how long to wait before asking again.
    fn claim(&self, bytes: usize, bps: u64) -> Option<Duration> {
        let now = Instant::now();
        self.with_schedule(|schedule| {
            let next = schedule.map_or(now, |s| {
                let owed = s.next.saturating_duration_since(now);
                if s.bps == bps {
                    s.next
                } else {
                    // The bytes still owed are the same; at the new speed they take another time.
                    now + scale(owed, s.bps, bps)
                }
            });
            if next > now {
                *schedule = Some(Schedule { next, bps });
                return Some(next - now);
            }
            let from = next.max(now.checked_sub(BURST).unwrap_or(now));
            let cost = nanos(bytes as u128 * NANOS_PER_SEC / u128::from(bps));
            *schedule = Some(Schedule {
                next: from + cost,
                bps,
            });
            None
        })
    }
}

async fn sleep_or_forever(wait: Option<Duration>) {
    match wait {
        Some(wait) => tokio::time::sleep(wait).await,
        None => std::future::pending().await,
    }
}

fn scale(owed: Duration, old_bps: u64, new_bps: u64) -> Duration {
    nanos(owed.as_nanos() * u128::from(old_bps) / u128::from(new_bps.max(1)))
}

/// At most an hour, so that adding it to an `Instant` cannot overflow.
fn nanos(value: u128) -> Duration {
    const MAX: u64 = 3_600 * 1_000_000_000;
    Duration::from_nanos(u64::try_from(value).unwrap_or(MAX).min(MAX))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    const CHUNK: usize = 16 * 1024;
    const CAP: u64 = 512 * 1024;

    /// Time `tasks` workers need for `chunks` chunks each.
    async fn run(pacer: &Arc<BandwidthPacer>, tasks: usize, chunks: usize) -> Duration {
        let started = Instant::now();
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..tasks {
            let pacer = Arc::clone(pacer);
            set.spawn(async move {
                for _ in 0..chunks {
                    pacer.take(CHUNK).await;
                }
            });
        }
        while set.join_next().await.is_some() {}
        started.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn all_workers_together_keep_to_the_limit() {
        for tasks in [1, 4, 16] {
            let pacer = Arc::new(BandwidthPacer::default());
            pacer.set_limit(Some(CAP));
            // 4 MiB at 512 KiB/s are 8 s; the last chunk is not waited for.
            let took = run(&pacer, tasks, 256 / tasks).await;
            assert!(
                (Duration::from_millis(7_800)..Duration::from_millis(8_200)).contains(&took),
                "{tasks} workers: {took:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_limit_nothing_waits() {
        let pacer = Arc::new(BandwidthPacer::default());
        assert_eq!(run(&pacer, 4, 1_000).await, Duration::ZERO);
        assert_eq!(pacer.limit(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_period_does_not_save_up_more_than_the_burst() {
        let pacer = Arc::new(BandwidthPacer::default());
        pacer.set_limit(Some(CAP));
        pacer.take(CHUNK).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        let took = run(&pacer, 1, 64).await;
        assert!(took > Duration::from_millis(1_800), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_limit_reaches_the_waiting_worker_at_once() {
        // Each case: 1 MiB owed at 1 KiB/s would take 1024 s.
        for (new, expected) in [
            (None, Duration::ZERO),
            (Some(1024 * 1024), Duration::from_secs(1)),
        ] {
            let pacer = Arc::new(BandwidthPacer::default());
            pacer.set_limit(Some(1024));
            pacer.take(1024 * 1024).await;
            let waiting = tokio::spawn({
                let pacer = Arc::clone(&pacer);
                async move { pacer.take(CHUNK).await }
            });
            tokio::time::sleep(Duration::from_secs(1)).await;
            let changed = Instant::now();
            pacer.set_limit(new);
            waiting.await.unwrap_or_default();
            let took = changed.elapsed();
            assert!(
                took.abs_diff(expected) < Duration::from_millis(10),
                "{took:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_hold_lasts_until_the_limit_changes() {
        let pacer = Arc::new(BandwidthPacer::default());
        pacer.set_limit(Some(0));
        assert!(pacer.is_on_hold());
        let day = Duration::from_hours(24);
        assert!(tokio::time::timeout(day, pacer.take(1)).await.is_err());
        assert!(
            tokio::time::timeout(day, pacer.wait_while_on_hold())
                .await
                .is_err()
        );
        let waiting = tokio::spawn({
            let pacer = Arc::clone(&pacer);
            async move { pacer.take(CHUNK).await }
        });
        tokio::task::yield_now().await;
        pacer.set_limit(None);
        assert!(tokio::time::timeout(day, waiting).await.is_ok());
        pacer.wait_while_on_hold().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_waiter_frees_its_place() {
        let pacer = Arc::new(BandwidthPacer::default());
        pacer.set_limit(Some(CAP));
        pacer.take(CHUNK).await;
        let gone = tokio::time::timeout(Duration::from_millis(1), pacer.take(CHUNK)).await;
        assert!(gone.is_err());
        let took = run(&pacer, 1, 1).await;
        assert!(took <= Duration::from_millis(32), "{took:?}");
    }
}
