//! The waiting line: downloads without a free place, downloads that try again after a network
//! failure, and what continues after a restart of the daemon.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dm_core::traits::MetadataStore as _;
use dm_ipc::ApiError;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadState, DownloadSummary, LinePlace};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::{DownloadManager, RunningTaskEntry, db_to_api_error, handoff};

/// Settings key of the downloads that a shutdown interrupted (JSON list of ids).
const INTERRUPTED_KEY: &str = "interrupted_downloads_v1";
/// Settings key of the order that the user gave the waiting line (JSON list of ids).
const ORDER_KEY: &str = "line_order_v1";

/// Waits before the first tries again. Later ones wait [`LATER_DELAY`].
const FIRST_DELAYS: [u64; 6] = [2, 5, 10, 20, 30, 60];
const LATER_DELAY: Duration = Duration::from_secs(300);
/// About four hours without any progress.
const MAX_TRIES: u32 = 54;
/// For an address that has never answered, which is more often a wrong address, and for a file
/// that starts again from its first byte each time.
const MAX_COSTLY_TRIES: u32 = 5;
/// How often a tripped VPN kill switch is looked at before interrupted downloads continue.
const KILL_SWITCH_POLL: Duration = Duration::from_secs(2);

pub(super) struct Waiting {
    pub(super) id: String,
    restart_from_zero: bool,
    /// Set after a network failure.
    not_before: Option<Instant>,
}

impl Waiting {
    pub(super) fn now(id: String) -> Self {
        Self {
            id,
            restart_from_zero: false,
            not_before: None,
        }
    }
}

/// Tries since the last progress of one download.
#[derive(Default)]
pub(super) struct Tries {
    all: u32,
    from_zero: u32,
    bytes: u64,
}

/// A failure that may pass by itself.
pub(super) struct NetworkFailure {
    pub(super) code: ErrorCode,
    pub(super) message: String,
    /// The server has answered this download before.
    pub(super) known_server: bool,
    /// The next run starts again from the first byte although this one received some.
    pub(super) from_zero: bool,
    pub(super) downloaded_bytes: u64,
    /// What the server asked for.
    pub(super) retry_after: Option<Duration>,
}

impl Tries {
    /// How long to wait before the next try, `None` when there is none.
    fn next_delay(&mut self, failure: &NetworkFailure) -> Option<Duration> {
        if failure.downloaded_bytes > self.bytes && !failure.from_zero {
            *self = Self {
                bytes: failure.downloaded_bytes,
                ..Self::default()
            };
        }
        let delay = usize::try_from(self.all)
            .ok()
            .and_then(|n| FIRST_DELAYS.get(n))
            .map_or(LATER_DELAY, |secs| Duration::from_secs(*secs));
        self.all += 1;
        self.from_zero += u32::from(failure.from_zero);
        let limit = if failure.known_server {
            MAX_TRIES
        } else {
            MAX_COSTLY_TRIES
        };
        (self.all <= limit && self.from_zero <= MAX_COSTLY_TRIES)
            .then(|| delay.max(failure.retry_after.unwrap_or_default()))
    }
}

/// What was running goes first, then what the user has put in an order, then the rest as it is.
fn sort_line(waiting: &mut [String], interrupted: &[String], order: &[String]) {
    waiting.sort_by_cached_key(|id| {
        let place = order.iter().position(|other| other == id);
        (!interrupted.contains(id), place.unwrap_or(usize::MAX))
    });
}

impl DownloadManager {
    fn max_running(&self) -> usize {
        usize::from(
            self.current_settings()
                .max_concurrent_downloads
                .clamp(1, 16),
        )
    }

    /// Whether `id` can start next to what is running: there is a place, also in its queue.
    fn has_place(&self, id: &str, running: &HashMap<String, RunningTaskEntry>) -> bool {
        running.len() < self.max_running() && self.queues.admits(id, running.keys())
    }

    /// `true` when it was in the line.
    pub(super) fn remove_from_queue(&self, id: &str) -> bool {
        self.queues.release(id);
        self.pending_queue.lock().is_ok_and(|mut queue| {
            let before = queue.len();
            queue.retain(|w| w.id != id);
            queue.len() != before
        })
    }

    pub(super) fn is_queued(&self, id: &str) -> bool {
        self.pending_queue
            .lock()
            .is_ok_and(|queue| queue.iter().any(|w| w.id == id))
    }

    /// Fills in the place of each waiting row.
    pub(super) fn add_line_places(&self, rows: &mut [DownloadSummary]) {
        let Ok(line) = self.pending_queue.lock() else {
            return;
        };
        for row in rows {
            if row.state == DownloadState::Queued {
                let place = line.iter().position(|w| w.id == row.id);
                row.line_place = place.and_then(|n| u32::try_from(n + 1).ok());
            }
        }
    }

    /// Moves a waiting download to another place. One that has started in the meantime stays.
    pub(super) async fn move_in_line(&self, id: &str, place: &LinePlace) -> Result<(), ApiError> {
        let order: Vec<String> = {
            let mut line = self
                .pending_queue
                .lock()
                .map_err(|_| ApiError::internal("waiting line lock poisoned"))?;
            let Some(from) = line.iter().position(|w| w.id == id) else {
                return Ok(());
            };
            let Some(moved) = line.remove(from) else {
                return Ok(());
            };
            let to = match place {
                LinePlace::First => 0,
                LinePlace::Last => line.len(),
                // It may have started. Then the download stays where it was.
                LinePlace::Before(other) => {
                    line.iter().position(|w| w.id == *other).unwrap_or(from)
                }
            };
            line.insert(to, moved);
            line.iter().map(|w| w.id.clone()).collect()
        };
        let list = serde_json::to_string(&order).map_err(|e| ApiError::internal(e.to_string()))?;
        self.store
            .set_setting(ORDER_KEY, list)
            .await
            .map_err(db_to_api_error)
    }

    /// A download waits for its next try after a network failure.
    pub(super) fn tries_again(&self) -> bool {
        self.pending_queue
            .lock()
            .is_ok_and(|queue| queue.iter().any(|w| w.not_before.is_some()))
    }

    pub(super) fn drain_queue(self: &Arc<Self>) {
        while !self.shutdown_token.is_cancelled() {
            let Ok(mut running) = self.running.lock() else {
                break;
            };
            let next = {
                if running.len() >= self.max_running() {
                    break;
                }
                let Ok(mut queue) = self.pending_queue.lock() else {
                    break;
                };
                let now = Instant::now();
                let ready = queue.iter().position(|w| {
                    w.not_before.is_none_or(|at| at <= now) && self.has_place(&w.id, &running)
                });
                ready.and_then(|place| queue.remove(place))
            };
            let Some(next) = next else {
                break;
            };
            self.start_registered(&mut running, next.id, next.restart_from_zero);
        }
    }

    /// A download that is resumed while all places are taken says that it waits.
    pub(super) async fn show_waiting(&self, id: &str, from: DownloadState) {
        let full = self
            .running
            .lock()
            .is_ok_and(|running| !self.has_place(id, &running));
        if !full || from == DownloadState::Queued {
            return;
        }
        let queued = self
            .store
            .update_state(id, DownloadState::Queued, false, None, None)
            .await;
        if queued.is_ok() {
            self.emit_state_change(id, from, DownloadState::Queued);
        }
    }

    /// Starts a download now, or puts it in the line when it has no place.
    pub(super) fn spawn_download_runner(self: &Arc<Self>, id: String, restart_from_zero: bool) {
        let Ok(mut running) = self.running.lock() else {
            return;
        };
        if running.contains_key(&id) {
            return;
        }
        {
            let Ok(mut queue) = self.pending_queue.lock() else {
                return;
            };
            if !self.has_place(&id, &running) {
                if let Some(waiting) = queue.iter_mut().find(|w| w.id == id) {
                    waiting.not_before = None;
                    waiting.restart_from_zero |= restart_from_zero;
                } else {
                    queue.push_back(Waiting {
                        restart_from_zero,
                        ..Waiting::now(id)
                    });
                }
                return;
            }
            queue.retain(|w| w.id != id);
        }
        self.start_registered(&mut running, id, restart_from_zero);
    }

    /// Downloads that wait after a network failure try again now. Returns how many there are.
    pub(super) fn hurry_retries(self: &Arc<Self>) -> u32 {
        let mut hurried = 0;
        if let Ok(mut queue) = self.pending_queue.lock() {
            for waiting in queue.iter_mut() {
                hurried += u32::from(waiting.not_before.take().is_some());
            }
        }
        if hurried > 0 {
            self.drain_queue();
        }
        hurried
    }

    /// Forgets the failed tries: the download is complete, or the user takes over.
    pub(super) fn forget_tries(&self, id: &str) {
        if let Ok(mut tries) = self.tries.lock() {
            tries.remove(id);
        }
    }

    /// Puts a download back in the line after a network failure. When it has failed too often, it
    /// becomes `Failed`.
    pub(super) async fn try_again_later(
        self: &Arc<Self>,
        id: &str,
        from: DownloadState,
        failure: NetworkFailure,
        cancel: &CancellationToken,
    ) {
        let delay = self
            .tries
            .lock()
            .ok()
            .and_then(|mut tries| tries.entry(id.to_owned()).or_default().next_delay(&failure));
        let Some(delay) = delay else {
            self.forget_tries(id);
            self.fail_download(id, from, failure.code, failure.message, true)
                .await;
            return;
        };
        let message = format!(
            "{}. Downdeck tries again by itself, next in {} s.",
            failure.message,
            delay.as_secs()
        );
        let next = if cancel.is_cancelled() {
            DownloadState::Paused
        } else {
            DownloadState::Queued
        };
        // Before it stands in the line, so that a pause that takes it out there is not undone.
        if let Err(err) = self
            .store
            .update_state(id, next, false, Some(failure.code), Some(message))
            .await
        {
            warn!(download_id = %id, error = %err, "failed recording a network failure");
        }
        self.emit_state_change(id, from, next);
        if next == DownloadState::Paused {
            return;
        }
        info!(download_id = %id, delay_s = delay.as_secs(), "network failure: trying again later");
        if let Ok(mut queue) = self.pending_queue.lock() {
            queue.push_back(Waiting {
                id: id.to_owned(),
                restart_from_zero: false,
                not_before: Some(Instant::now() + delay),
            });
        }
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                // A little more, so that the entry is due for certain.
                () = tokio::time::sleep(delay + Duration::from_millis(20)) => mgr.drain_queue(),
                () = mgr.shutdown_token.cancelled() => {}
            }
        });
    }

    /// Remembers what a shutdown stopped, for [`Self::continue_unfinished`].
    pub(super) async fn note_interrupted(&self, ids: &[String]) {
        let mut stopped = Vec::new();
        for id in ids {
            if let Ok(detail) = self.store.get_download(id).await
                && detail.summary.state == DownloadState::Paused
            {
                stopped.push(id);
            }
        }
        if stopped.is_empty() {
            return;
        }
        let saved = match serde_json::to_string(&stopped) {
            Ok(list) => self.store.set_setting(INTERRUPTED_KEY, list).await,
            Err(_) => return,
        };
        if let Err(error) = saved {
            warn!(%error, "could not save which downloads the shutdown interrupted");
        }
    }

    /// After a start: downloads that a shutdown or a crash interrupted go on, and so do the
    /// waiting ones, in the order that the user gave them, or else in which they were added. What
    /// the user paused stays paused.
    pub async fn continue_unfinished(self: &Arc<Self>, crashed: &[String]) {
        let mut interrupted: Vec<String> = match self.store.get_setting(INTERRUPTED_KEY).await {
            Ok(Some(list)) => serde_json::from_str(&list).unwrap_or_default(),
            _ => Vec::new(),
        };
        interrupted.extend(crashed.iter().cloned());
        let metered = self.metered.paused();
        for id in &interrupted {
            let paused = self
                .store
                .get_download(id)
                .await
                .is_ok_and(|d| d.summary.state == DownloadState::Paused);
            // One that was handed off belongs to the remote now.
            let handed_off = self
                .has_mark(handoff::HANDOFF_KEY, id)
                .await
                .unwrap_or(true);
            if paused && !handed_off && !metered.contains(id) {
                let _ = self
                    .store
                    .update_state(id, DownloadState::Queued, false, None, None)
                    .await;
            }
        }
        // Last: after a crash before this point the same downloads go on at the next start.
        let _ = self.store.delete_setting(INTERRUPTED_KEY).await;
        let mut waiting = match self.store.list_queued_ids_in_order().await {
            Ok(ids) => ids,
            Err(error) => {
                warn!(%error, "could not read the waiting downloads");
                return;
            }
        };
        if waiting.is_empty() {
            return;
        }
        let order: Vec<String> = match self.store.get_setting(ORDER_KEY).await {
            Ok(Some(list)) => serde_json::from_str(&list).unwrap_or_default(),
            _ => Vec::new(),
        };
        sort_line(&mut waiting, &interrupted, &order);
        info!(downloads = waiting.len(), "continuing unfinished downloads");
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            // They would all fail while the VPN is not up yet.
            while mgr.kill_switch_is_tripped().await {
                tokio::select! {
                    () = tokio::time::sleep(KILL_SWITCH_POLL) => {}
                    () = mgr.shutdown_token.cancelled() => return,
                }
            }
            for id in waiting {
                // The user may have paused or removed it in the meantime.
                let queued = mgr
                    .store
                    .get_download(&id)
                    .await
                    .is_ok_and(|d| d.summary.state == DownloadState::Queued);
                if queued {
                    mgr.spawn_download_runner(id, false);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(downloaded_bytes: u64) -> NetworkFailure {
        NetworkFailure {
            code: ErrorCode::InternalError,
            message: String::new(),
            known_server: true,
            from_zero: false,
            downloaded_bytes,
            retry_after: None,
        }
    }

    fn count(mut tries: Tries, failure: &NetworkFailure) -> usize {
        std::iter::from_fn(|| tries.next_delay(failure)).count()
    }

    #[test]
    fn waits_grow_and_progress_starts_them_again() {
        let mut tries = Tries::default();
        let waits: Vec<u64> = (0..8)
            .filter_map(|_| tries.next_delay(&failure(0)))
            .map(|d| d.as_secs())
            .collect();
        assert_eq!(waits, [2, 5, 10, 20, 30, 60, 300, 300]);
        assert_eq!(tries.next_delay(&failure(1)), Some(Duration::from_secs(2)));
        assert_eq!(tries.next_delay(&failure(1)), Some(Duration::from_secs(5)));
    }

    #[test]
    fn after_a_start_the_order_of_the_user_counts() {
        let ids = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
        let mut waiting = ids("abcdef");
        sort_line(&mut waiting, &ids("e"), &ids("dxb"));
        assert_eq!(waiting, ids("edbacf"));
    }

    #[test]
    fn it_ends_and_costly_tries_end_soon() {
        assert_eq!(count(Tries::default(), &failure(0)), 54);
        let unknown = NetworkFailure {
            known_server: false,
            ..failure(0)
        };
        assert_eq!(count(Tries::default(), &unknown), 5);
        // Each run gets a little further, but starts again from zero.
        let mut tries = Tries::default();
        let from_zero = (1..100)
            .map_while(|bytes| {
                tries.next_delay(&NetworkFailure {
                    from_zero: true,
                    ..failure(bytes)
                })
            })
            .count();
        assert_eq!(from_zero, 5);
    }

    #[test]
    fn the_server_can_ask_for_a_longer_wait() {
        let asked = NetworkFailure {
            retry_after: Some(Duration::from_secs(40)),
            ..failure(0)
        };
        let delay = Tries::default().next_delay(&asked);
        assert_eq!(delay, Some(Duration::from_secs(40)));
    }
}
