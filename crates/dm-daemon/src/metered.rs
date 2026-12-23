//! Automatic pause on metered connections (`pause_on_metered`, off by default).
//!
//! One task asks the operating system every [`POLL`] while it matters. It pauses what runs or
//! waits, remembers exactly those downloads in SQLite, and later resumes only them. Whatever the
//! user does to a download by hand takes it out of that list for good.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dm_core::traits::BoxFuture;
use dm_platform::metered::{ConnectionCost, ConnectionCostMonitor, MeteredError};
use dm_protocol::v1::MeteredStatus;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::orchestrator::DownloadManager;

/// Time between two questions. Two of them, with [`dm_platform::metered::QUERY_TIMEOUT`] each,
/// still react within the promised 35 s.
pub const POLL: Duration = Duration::from_secs(15);

/// Where the status comes from; tests replace the operating system.
pub trait MeteredSource: Send + Sync + 'static {
    fn cost(&self) -> BoxFuture<'_, Result<ConnectionCost, MeteredError>>;
}

impl MeteredSource for ConnectionCostMonitor {
    fn cost(&self) -> BoxFuture<'_, Result<ConnectionCost, MeteredError>> {
        Box::pin(self.query())
    }
}

#[derive(Debug, Default)]
struct State {
    status: MeteredStatus,
    /// Paused by this policy and by nobody else. Saved in SQLite.
    paused: BTreeSet<String>,
    /// Resumed by the user on this metered connection: left alone until it changes.
    overridden: HashSet<String>,
}

/// What the policy remembers.
#[derive(Debug, Default)]
pub struct MeteredPolicy {
    state: Mutex<State>,
    wake: Notify,
}

impl MeteredPolicy {
    /// `paused` as saved before the restart.
    #[must_use]
    pub fn restored(paused: BTreeSet<String>) -> Self {
        Self {
            state: Mutex::new(State {
                paused,
                ..State::default()
            }),
            wake: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn status(&self) -> MeteredStatus {
        self.lock().status
    }

    #[must_use]
    pub fn has_paused(&self, id: &str) -> bool {
        self.lock().paused.contains(id)
    }

    #[must_use]
    pub fn paused(&self) -> BTreeSet<String> {
        self.lock().paused.clone()
    }

    #[must_use]
    pub fn is_overridden(&self, id: &str) -> bool {
        self.lock().overridden.contains(id)
    }

    pub fn note_paused(&self, id: &str) {
        self.lock().paused.insert(id.to_owned());
    }

    /// The user (or the end of the download) decides about `id` from now on. Returns whether the
    /// saved list changed.
    pub fn release(&self, id: &str) -> bool {
        self.lock().paused.remove(id)
    }

    /// The user wants `id` to run although the connection is metered. Returns whether the saved
    /// list changed.
    pub fn override_for(&self, id: &str) -> bool {
        let mut state = self.lock();
        if state.status == MeteredStatus::Metered {
            state.overridden.insert(id.to_owned());
        }
        state.paused.remove(id)
    }

    /// Asks again now: the setting changed, or a download started.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    fn set_status(&self, status: MeteredStatus) {
        let mut state = self.lock();
        if state.status != status {
            info!(?status, "connection cost changed");
            // "Unknown" is an answer that did not come, not another connection.
            if status == MeteredStatus::Unmetered {
                state.overridden.clear();
            }
            state.status = status;
        }
    }

    /// Nobody asks for the status now, so what the user said about this connection ends too.
    fn switched_off(&self) {
        self.set_status(MeteredStatus::Unknown);
        self.lock().overridden.clear();
    }
}

/// Runs the policy until `shutdown`.
pub fn spawn_metered_watcher(
    manager: Arc<DownloadManager>,
    source: Arc<dyn MeteredSource>,
    poll: Duration,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reported = false;
        loop {
            let policy = manager.metered();
            if manager.metered_status_matters() {
                let status = match source.cost().await {
                    Ok(ConnectionCost::Metered) => MeteredStatus::Metered,
                    Ok(ConnectionCost::Unmetered) => MeteredStatus::Unmetered,
                    Err(error) => {
                        // Once: a server without NetworkManager would repeat it for ever.
                        if !reported {
                            reported = true;
                            warn!(%error, "connection cost unknown; treated as not metered");
                        }
                        MeteredStatus::Unknown
                    }
                };
                policy.set_status(status);
                manager.apply_metered_policy().await;
            } else {
                policy.switched_off();
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(poll) => {}
                () = policy.wake.notified() => {}
            }
        }
    })
}
