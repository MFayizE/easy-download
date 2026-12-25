//! The speeds of the running downloads, and their total.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A download that reports nothing for this long does not count any more.
const STALE: Duration = Duration::from_secs(5);

type Reported = HashMap<String, (u64, Instant)>;

#[derive(Clone, Default)]
pub(super) struct Speeds(Arc<Mutex<Reported>>);

impl Speeds {
    fn lock(&self) -> MutexGuard<'_, Reported> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the speed of one download and returns the total.
    pub(super) fn report(&self, id: &str, bps: u64) -> u64 {
        self.lock().insert(id.to_owned(), (bps, Instant::now()));
        self.total()
    }

    pub(super) fn total(&self) -> u64 {
        let mut speeds = self.lock();
        speeds.retain(|_, (_, at)| at.elapsed() <= STALE);
        speeds
            .values()
            .fold(0, |total, (bps, _)| total.saturating_add(*bps))
    }

    pub(super) fn forget(&self, id: &str) {
        self.lock().remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::Speeds;

    #[test]
    fn the_total_has_every_download_once() {
        let speeds = Speeds::default();
        assert_eq!(speeds.report("a", 100), 100);
        assert_eq!(speeds.report("b", 50), 150);
        assert_eq!(speeds.report("a", 10), 60);
        speeds.forget("b");
        assert_eq!(speeds.total(), 10);
    }
}
