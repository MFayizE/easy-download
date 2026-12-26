//! Named queues: a number of places, a speed limit and hours of their own. A download without one
//! is in the main queue, which has only what the settings say for everything.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use dm_core::QueueRegistry;
use dm_core::traits::MetadataStore as _;
use dm_db::SqliteStore;
use dm_ipc::ApiError;
use dm_net::{BandwidthPacer, SecureHttpTransport};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadQueueSpec, DownloadState, DownloadSummary, ThrottleReason};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::queue::Waiting;
use super::{DownloadManager, EphemeralJobConfig, db_to_api_error};
use crate::governor::EffectiveLimit;

/// The queue that every daemon has.
const MAIN: &str = "default";
/// Settings key: which download is in which queue (JSON object).
const MEMBERS_KEY: &str = "queue_members_v1";
/// Settings key: the own speed limits of downloads (JSON object).
const LIMITS_KEY: &str = "own_limits_v1";
/// How often the clock is looked at while a queue has hours.
const TICK: Duration = Duration::from_secs(20);

#[derive(Default)]
struct State {
    registry: QueueRegistry,
    members: BTreeMap<String, String>,
    /// The speed limit of each queue, shared by its running downloads.
    pacers: HashMap<String, Arc<BandwidthPacer>>,
    /// Bytes per second for single downloads.
    limits: BTreeMap<String, u64>,
    /// The limit of each running download, inside the one of its queue.
    own: HashMap<String, Weak<BandwidthPacer>>,
    /// Downloads whose run ends because of their queue. They go back in the line and not to
    /// `Paused`, unless the user decides otherwise in the meantime.
    returning: HashSet<String>,
}

impl State {
    /// `None` for the main queue, also when the queue of the download was removed.
    fn queue_of(&self, id: &str) -> Option<&DownloadQueueSpec> {
        let spec = self.registry.get_or_default(self.members.get(id)?);
        (spec.id != MAIN).then_some(spec)
    }

    fn is_open(&self, id: &str, hour: u8) -> bool {
        self.queue_of(id)
            .is_none_or(|queue| QueueRegistry::is_active_at_hour(queue, hour))
    }
}

#[derive(Default)]
pub(super) struct Queues {
    state: Mutex<State>,
    wake: tokio::sync::Notify,
    /// Orders the writes of the members.
    saving: tokio::sync::Mutex<()>,
}

/// The queues of the settings, beside the main one.
pub(super) fn checked(specs: Vec<DownloadQueueSpec>) -> Result<QueueRegistry, ApiError> {
    let refused = |why: &str| ApiError::bad_request(ErrorCode::InvalidUrl, why.to_owned());
    let mut registry = QueueRegistry::new();
    for spec in specs {
        if registry.list().iter().any(|known| known.id == spec.id) {
            return Err(refused("two queues have the same id"));
        }
        registry.upsert(spec).map_err(refused)?;
    }
    Ok(registry)
}

/// The queues as they are stored and shown: without the main one.
pub(super) fn named(registry: &QueueRegistry) -> Vec<DownloadQueueSpec> {
    let all = registry.list().iter();
    all.filter(|queue| queue.id != MAIN).cloned().collect()
}

impl Queues {
    pub(super) async fn load(store: &SqliteStore, specs: Vec<DownloadQueueSpec>) -> Self {
        let members = store.get_setting(MEMBERS_KEY).await.ok().flatten();
        let limits = store.get_setting(LIMITS_KEY).await.ok().flatten();
        Self {
            state: Mutex::new(State {
                registry: checked(specs).unwrap_or_default(),
                members: members
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
                limits: limits
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
                ..State::default()
            }),
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the queues. Running downloads get the new speed limits at once.
    pub(super) fn set(&self, registry: QueueRegistry) {
        let mut state = self.lock();
        for (id, pacer) in &state.pacers {
            let queue = registry.list().iter().find(|queue| queue.id == *id);
            pacer.set_limit(queue.and_then(|queue| queue.max_bps));
        }
        state.registry = registry;
        drop(state);
        self.wake.notify_one();
    }

    /// Whether the queue of `id` has a place now, next to what is running.
    pub(super) fn admits<'a>(&self, id: &str, running: impl Iterator<Item = &'a String>) -> bool {
        let state = self.lock();
        let Some(queue) = state.queue_of(id) else {
            return true;
        };
        let same = running
            .filter(|other| state.queue_of(other).is_some_and(|q| q.id == queue.id))
            .count();
        same < usize::from(queue.max_concurrent)
            && QueueRegistry::is_active_at_hour(queue, dm_platform::local_weekday_hour().1)
    }

    fn have_hours(&self) -> bool {
        let state = self.lock();
        let mut queues = state.registry.list().iter();
        queues.any(|queue| queue.schedule_start_hour.is_some())
    }

    /// Lets the user decide about `id`: it does not go back in the line by itself.
    pub(super) fn release(&self, id: &str) {
        self.lock().returning.remove(id);
    }

    pub(super) fn release_all(&self) {
        self.lock().returning.clear();
    }

    /// Fills in the queue and the limit of each row.
    pub(super) fn describe(&self, rows: &mut [DownloadSummary]) {
        let state = self.lock();
        for row in rows {
            row.max_bps = state.limits.get(&row.id).copied();
            row.queue = state.queue_of(&row.id).map(|queue| queue.id.clone());
        }
    }

    /// The limit for one download: the lowest one of its own, its queue and all together.
    pub(super) fn limit_of(&self, id: &str, shared: EffectiveLimit) -> EffectiveLimit {
        let state = self.lock();
        let queue = state.queue_of(id).and_then(|queue| queue.max_bps);
        let own = state.limits.get(id).copied().into_iter().chain(queue).min();
        drop(state);
        match own {
            Some(bps) if shared.max_bps.is_none_or(|all| bps < all) => EffectiveLimit {
                max_bps: Some(bps),
                paused: false,
                reason: ThrottleReason::Manual,
            },
            _ => shared,
        }
    }

    async fn save(&self, store: &SqliteStore) -> Result<(), ApiError> {
        let _order = self.saving.lock().await;
        let (members, limits) = {
            let state = self.lock();
            (
                serde_json::to_string(&state.members),
                serde_json::to_string(&state.limits),
            )
        };
        for (key, json) in [(MEMBERS_KEY, members), (LIMITS_KEY, limits)] {
            let json = json.map_err(|e| ApiError::internal(e.to_string()))?;
            store
                .set_setting(key, json)
                .await
                .map_err(db_to_api_error)?;
        }
        Ok(())
    }

    /// Forgets a removed download.
    pub(super) async fn forget(&self, id: &str, store: &SqliteStore) {
        let known = {
            let mut state = self.lock();
            let limited = state.limits.remove(id).is_some();
            state.members.remove(id).is_some() || limited
        };
        if known && let Err(error) = self.save(store).await {
            warn!(error = %error.envelope.error.message, "could not save the queues");
        }
    }
}

/// Starts and ends the hours of the queues.
pub fn spawn_queue_clock(
    manager: Arc<DownloadManager>,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            manager.follow_queues();
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = manager.queues.wake.notified() => {}
                () = tokio::time::sleep(TICK), if manager.queues.have_hours() => {}
            }
        }
    })
}

impl DownloadManager {
    /// The transport for the bytes of a download, with the speed limits that count for it.
    pub(super) fn paced_transport(
        &self,
        id: &str,
        config: &EphemeralJobConfig,
    ) -> Arc<SecureHttpTransport> {
        let transport = self.job_transport(config);
        Arc::new(transport.paced_by(self.pacer_for(id)))
    }

    /// The own speed limit of a run, inside the one of its queue, inside the one for all.
    pub(super) fn pacer_for(&self, id: &str) -> Arc<BandwidthPacer> {
        let mut state = self.queues.lock();
        let outer = match state.queue_of(id).cloned() {
            None => self.transport.shared_pacer(),
            Some(queue) => {
                let pacer = state.pacers.entry(queue.id).or_insert_with(|| {
                    let pacer = BandwidthPacer::within(self.transport.shared_pacer());
                    pacer.set_limit(queue.max_bps);
                    Arc::new(pacer)
                });
                Arc::clone(pacer)
            }
        };
        let own = Arc::new(BandwidthPacer::within(outer));
        own.set_limit(state.limits.get(id).copied());
        state.own.retain(|_, pacer| pacer.strong_count() > 0);
        state.own.insert(id.to_owned(), Arc::downgrade(&own));
        own
    }

    /// Sets the speed limit of one download, also while it runs. `Some(0)` removes it, `None`
    /// changes nothing.
    pub(super) async fn set_own_limit(&self, id: &str, bps: Option<u64>) -> Result<(), ApiError> {
        let Some(bps) = bps else {
            return Ok(());
        };
        let limit = Some(bps).filter(|bps| *bps > 0);
        {
            let mut state = self.queues.lock();
            match limit {
                Some(bps) => state.limits.insert(id.to_owned(), bps),
                None => state.limits.remove(id),
            };
            if let Some(pacer) = state.own.get(id).and_then(Weak::upgrade) {
                pacer.set_limit(limit);
            }
        }
        self.queues.save(&self.store).await
    }

    /// Ends the runs that `ends` names. They go back in the line.
    fn send_back(&self, ends: impl Fn(&State, &str) -> bool) {
        let Ok(running) = self.running.lock() else {
            return;
        };
        let mut state = self.queues.lock();
        for (id, entry) in running.iter() {
            if ends(&state, id) && state.returning.insert(id.clone()) {
                info!(download_id = %id, "its queue takes the download back in the line");
                entry.pause_requested.store(true, Ordering::SeqCst);
                entry.cancel.cancel();
            }
        }
    }

    /// Stops what runs in a closed queue, and starts what waits in an open one.
    fn follow_queues(self: &Arc<Self>) {
        let (_, hour) = dm_platform::local_weekday_hour();
        self.send_back(|state, id| !state.is_open(id, hour));
        self.drain_queue();
    }

    /// The last step of a run before it leaves the registry: one that its queue has ended stands in
    /// the line again.
    pub(super) async fn back_in_line(&self, id: &str) {
        if !self.queues.lock().returning.remove(id) {
            return;
        }
        let paused = self
            .store
            .get_download(id)
            .await
            .is_ok_and(|d| d.summary.state == DownloadState::Paused);
        let queued = self
            .store
            .update_state(id, DownloadState::Queued, false, None, None);
        if paused && queued.await.is_ok() {
            self.emit_state_change(id, DownloadState::Paused, DownloadState::Queued);
            if let Ok(mut line) = self.pending_queue.lock() {
                line.push_back(Waiting::now(id.to_owned()));
            }
        }
    }

    /// Puts a download in another queue. A run starts again there.
    pub(super) async fn move_to_queue(&self, id: &str, queue: &str) -> Result<(), ApiError> {
        let moved = {
            let mut state = self.queues.lock();
            if !state.registry.list().iter().any(|known| known.id == queue) {
                return Err(ApiError::not_found(format!("queue `{queue}` not found")));
            }
            let before = if queue == MAIN {
                state.members.remove(id)
            } else {
                state.members.insert(id.to_owned(), queue.to_owned())
            };
            before.as_deref().unwrap_or(MAIN) != queue
        };
        if moved {
            self.queues.save(&self.store).await?;
            self.send_back(|_, other| other == id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(id: &str, change: impl Fn(&mut DownloadQueueSpec)) -> DownloadQueueSpec {
        let mut spec = DownloadQueueSpec {
            id: id.to_owned(),
            name: id.to_owned(),
            ..DownloadQueueSpec::default()
        };
        change(&mut spec);
        spec
    }

    fn queues(specs: Vec<DownloadQueueSpec>, members: &[(&str, &str)]) -> Queues {
        let pairs = members.iter();
        Queues {
            state: Mutex::new(State {
                registry: checked(specs).unwrap_or_default(),
                members: pairs.map(|(a, b)| ((*a).into(), (*b).into())).collect(),
                ..State::default()
            }),
            ..Queues::default()
        }
    }

    #[test]
    fn a_queue_has_its_own_places() {
        let two = queues(
            vec![
                queue("night", |q| q.max_concurrent = 1),
                queue("off", |q| q.enabled = false),
            ],
            &[
                ("a", "night"),
                ("b", "night"),
                ("c", "off"),
                ("d", "removed"),
            ],
        );
        let running = ["a".to_owned(), "x".to_owned()];
        assert!(!two.admits("b", running.iter()), "its only place is taken");
        assert!(two.admits("b", running[1..].iter()));
        assert!(!two.admits("c", [].iter()), "switched off");
        // Neither the main queue nor a removed one holds anything back.
        assert!(two.admits("x", running.iter()) && two.admits("d", running.iter()));
    }

    #[test]
    fn the_lower_limit_counts() {
        let slow = queues(
            vec![queue("slow", |q| q.max_bps = Some(100))],
            &[("a", "slow")],
        );
        let shared = |max_bps| EffectiveLimit {
            max_bps,
            paused: false,
            reason: ThrottleReason::Schedule,
        };
        assert_eq!(slow.limit_of("a", shared(None)).max_bps, Some(100));
        assert_eq!(slow.limit_of("a", shared(Some(50))), shared(Some(50)));
        assert_eq!(slow.limit_of("b", shared(None)).max_bps, None);
    }

    #[test]
    fn wrong_queues_are_refused() {
        for wrong in [
            vec![queue(MAIN, |_| {})],
            vec![queue("a", |_| {}), queue("a", |_| {})],
            vec![queue("A b", |_| {})],
        ] {
            assert!(checked(wrong).is_err());
        }
        let good = checked(vec![queue("a", |_| {})]).map(|registry| named(&registry).len());
        assert_eq!(good.ok(), Some(1));
    }
}
