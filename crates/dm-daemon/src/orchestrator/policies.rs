//! What acts on all downloads together: the shared speed limit, the pause on metered connections
//! and the measurements behind "Why is this slow?". Also the runner of `yt-dlp` jobs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dm_core::traits::{IntegrityVerifier as _, MetadataStore as _};
use dm_db::SqliteStore;
use dm_ipc::ApiError;
use dm_net::TransferMeter;
use dm_postproc::media::runner::{YtDlpReport, parse_ytdlp_report, run_ytdlp};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    ChecksumAlgo, DownloadDiagnostics, DownloadEvent, DownloadState, DownloadSummary,
    MediaEnqueueRequest, MeteredStatus, PauseReason, RecentFoldersResponse, ThrottleReason,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::streams::Reporter;
use super::{DownloadManager, RunningTaskEntry, db_to_api_error, now_epoch_ms};
use crate::diagnostics::{self, Observation};
use crate::governor::{ActiveRttSample, EffectiveLimit, SystemSlotClock};
use crate::metered::MeteredPolicy;
use crate::protocols_api::ProtocolSuccess;

const METERED_DB_KEY: &str = "metered_paused_v1";
/// The schedule is looked at once a second while something runs.
const GOVERNOR_TICK: Duration = Duration::from_secs(1);

/// How many folders `GET /v1/folders/recent` offers.
const RECENT_FOLDERS: usize = 5;
/// How many are looked at, because some no longer exist.
const RECENT_FOLDER_CANDIDATES: usize = 20;
/// How long their checks may take together.
const RECENT_FOLDER_DEADLINE: Duration = Duration::from_millis(1_500);
/// Adaptive steps are defined for epochs of two seconds.
const TICKS_PER_EPOCH: u32 = 2;

/// Keeps the shared limit equal to what the settings, the schedule and the adaptive controller
/// ask for. Changes by the user apply at once; this task follows the clock and the latency, and
/// sleeps without a timer while there is nothing to follow.
pub fn spawn_speed_governor(
    manager: Arc<DownloadManager>,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks = 0u32;
        loop {
            manager.apply_speed_limit();
            let (follows_clock, adaptive) = manager.governor.lock().map_or((false, false), |g| {
                (g.schedule().enabled, g.schedule().adaptive.enabled)
            });
            let ticking = (follows_clock || adaptive) && manager.is_transferring();
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = manager.speed_wake.notified() => {}
                () = tokio::time::sleep(GOVERNOR_TICK), if ticking => {
                    ticks = ticks.wrapping_add(1);
                    if adaptive && ticks.is_multiple_of(TICKS_PER_EPOCH) {
                        manager.step_adaptive_limit();
                    }
                }
            }
        }
    })
}

impl DownloadManager {
    // ----- shared speed limit ---------------------------------------------------------------

    pub(super) fn effective_limit(&self) -> EffectiveLimit {
        let manual = self.current_settings().global_max_bps;
        self.governor.lock().map_or(
            EffectiveLimit {
                max_bps: None,
                paused: false,
                reason: ThrottleReason::None,
            },
            |governor| governor.effective_limit(manual, &SystemSlotClock),
        )
    }

    fn apply_speed_limit(&self) {
        self.transport
            .pacer()
            .set_limit(self.effective_limit().max_bps);
    }

    /// After a change by the user: applies it now and lets the governor look at the new schedule.
    pub(super) fn refresh_speed_limit(&self) {
        self.apply_speed_limit();
        self.speed_wake.notify_one();
    }

    fn is_transferring(&self) -> bool {
        self.running.lock().is_ok_and(|running| !running.is_empty())
    }

    fn all_meters(&self) -> Vec<Arc<TransferMeter>> {
        self.meters
            .lock()
            .map(|meters| meters.values().cloned().collect())
            .unwrap_or_default()
    }

    /// One epoch of the adaptive controller, fed with how long servers took to answer the
    /// requests that transfers made anyway.
    fn step_adaptive_limit(&self) {
        let meters = self.all_meters();
        let current_bps = meters.iter().map(|m| m.read().speed_bps).sum();
        let worst = meters
            .iter()
            .filter_map(|m| m.take_fresh_latency())
            .max_by_key(|(average, best)| u64::from(*average) * 1000 / u64::from(*best));
        let Ok(mut governor) = self.governor.lock() else {
            return;
        };
        let (rtt_ewma_ms, rtt_base_ms) = match worst {
            Some(pair) => pair,
            // No request since the last epoch: nothing speaks for a lower limit, so an existing
            // one recovers.
            None if governor.is_rtt_capped() => (1, 1),
            None => return,
        };
        governor.step_rtt_epoch(ActiveRttSample {
            rtt_ewma_ms,
            rtt_base_ms,
            current_bps,
            active_downloads: meters.len() as u64,
        });
    }

    // ----- measurements ---------------------------------------------------------------------

    pub(super) fn transfer_starts(&self, id: &str) {
        if let Ok(mut meters) = self.meters.lock() {
            meters.insert(id.to_owned(), Arc::default());
        }
        self.speed_wake.notify_one();
        self.awake_wake.notify_one();
        if self.current_settings().pause_on_metered {
            self.metered.wake();
        }
    }

    pub(super) fn transfer_ended(&self, id: &str) {
        if let Ok(mut meters) = self.meters.lock() {
            meters.remove(id);
        }
        self.speeds.forget(id);
        self.awake_wake.notify_one();
    }

    /// The meter of a running transfer.
    pub(super) fn meter(&self, id: &str) -> Arc<TransferMeter> {
        self.meters
            .lock()
            .ok()
            .and_then(|meters| meters.get(id).cloned())
            .unwrap_or_default()
    }

    /// The stored count has only whole blocks and is seconds old; without ranges it stays `0` to
    /// the end. A browser hands its download over once this one has received bytes, so it needs
    /// the count of now. Every answer has the same count as the events, or a bar would go back.
    pub(super) fn add_live_bytes(&self, summary: &mut DownloadSummary) {
        if summary.state != DownloadState::Running {
            return;
        }
        let here = self.meter(&summary.id).position();
        let live = summary.total_bytes.map_or(here, |t| here.min(t));
        summary.downloaded_bytes = summary.downloaded_bytes.max(live);
    }

    /// `GET /v1/downloads/{id}/diagnostics`: reads memory and one row, and contacts nobody.
    pub(super) async fn diagnose(&self, id: String) -> Result<DownloadDiagnostics, ApiError> {
        let state = self
            .store
            .get_download(&id)
            .await
            .map_err(db_to_api_error)?
            .summary
            .state;
        if state == DownloadState::Paused && self.metered.has_paused(&id) {
            return Ok(diagnostics::metered_pause(id, state));
        }
        let meter = self.meters.lock().ok().and_then(|m| m.get(&id).cloned());
        let Some(meter) = meter.filter(|_| state == DownloadState::Running) else {
            return Ok(diagnostics::nothing_to_measure(id, state));
        };
        let peers = self.protocols.peer_snapshot(&id).map(|swarm| {
            let seeds = swarm.webseeds.iter().filter(|w| !w.evicted).count();
            swarm
                .peer_count
                .saturating_add(u32::try_from(seeds).unwrap_or(u32::MAX))
        });
        let now = Instant::now();
        let seen = Observation {
            // Only HTTP transfers and native streams report to their meter.
            reading: Some(meter.read_at(now)).filter(|r| peers.is_none() || r.speed_bps > 0),
            limit: self.queues.limit_of(&id, self.effective_limit()),
            peers,
        };
        Ok(diagnostics::diagnose(id, state, &seen, now))
    }

    /// `GET /v1/folders/recent`: up to five folders that still exist and accept files. A remote
    /// caller sees only those inside its destination root.
    pub(super) async fn recent_folders(&self) -> Result<RecentFoldersResponse, ApiError> {
        let known = self
            .store
            .recent_folders(RECENT_FOLDER_CANDIDATES)
            .await
            .map_err(db_to_api_error)?;
        let remote_root = dm_ipc::caller::current().map(|caller| caller.dest_root);
        // Checked in parallel under one deadline: a disconnected network drive answers slowly.
        let checks: Vec<_> = known
            .into_iter()
            .map(|folder| {
                let root = remote_root.clone();
                tokio::task::spawn_blocking(move || {
                    let path = Path::new(&folder);
                    let offered = path.is_absolute()
                        && root.is_none_or(|root| {
                            dm_ipc::caller::confine_to_root(path, &root).is_ok()
                        })
                        && dm_platform::folder_is_writable(path);
                    offered.then_some(folder)
                })
            })
            .collect();
        let deadline = tokio::time::Instant::now() + RECENT_FOLDER_DEADLINE;
        let mut folders: Vec<String> = Vec::new();
        for check in checks {
            if let Ok(Ok(Some(folder))) = tokio::time::timeout_at(deadline, check).await
                && !folders.iter().any(|known| same_folder(known, &folder))
            {
                folders.push(folder);
            }
        }
        folders.truncate(RECENT_FOLDERS);
        Ok(RecentFoldersResponse { folders })
    }

    // ----- metered connections --------------------------------------------------------------

    pub(super) async fn load_metered_policy(store: &SqliteStore) -> MeteredPolicy {
        let saved = store.get_setting(METERED_DB_KEY).await.ok().flatten();
        MeteredPolicy::restored(
            saved
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default(),
        )
    }

    /// The policy, for its watcher.
    #[must_use]
    pub fn metered(&self) -> &MeteredPolicy {
        &self.metered
    }

    /// Whether anything depends on the connection cost: the setting, downloads it paused, or a
    /// transfer during which the desktop app may suggest the setting.
    #[must_use]
    pub fn metered_status_matters(&self) -> bool {
        self.current_settings().pause_on_metered
            || !self.metered.paused().is_empty()
            || self.is_transferring()
    }

    async fn save_metered(&self) {
        let _writing = self.metered_save.lock().await;
        let saved = match serde_json::to_string(&self.metered.paused()) {
            Ok(json) => self
                .store
                .set_setting(METERED_DB_KEY, json)
                .await
                .map_err(|e| e.to_string()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = saved {
            warn!(%error, "could not save which downloads wait for an unmetered connection");
        }
    }

    /// The user decided about these downloads: they will not be resumed automatically.
    pub(super) async fn release_metered(&self, ids: impl IntoIterator<Item = &str>) {
        let mut changed = false;
        for id in ids {
            changed |= self.metered.release(id);
        }
        if changed {
            self.save_metered().await;
        }
    }

    /// The user resumes `id`: it may run on this metered connection.
    pub(super) async fn override_metered(&self, id: &str) {
        if self.metered.override_for(id) {
            self.save_metered().await;
        }
    }

    /// What is known about these rows outside their table: why the daemon paused them, their
    /// queues, places in the line and limits.
    pub(super) fn add_reasons(&self, rows: &mut [DownloadSummary]) {
        self.queues.describe(rows);
        self.add_line_places(rows);
        self.plans.describe(rows);
        self.add_torrents(rows);
        let automatic = self.metered.paused();
        for row in rows {
            if row.state == DownloadState::Paused && automatic.contains(&row.id) {
                row.pause_reason = Some(PauseReason::Metered);
            }
        }
    }

    /// Pauses or resumes what the current connection cost asks for.
    pub async fn apply_metered_policy(self: &Arc<Self>) {
        if self.current_settings().pause_on_metered
            && self.metered.status() == MeteredStatus::Metered
        {
            self.pause_for_metered().await;
        } else if !self.metered.paused().is_empty() && !self.kill_switch_is_tripped().await {
            self.resume_after_metered().await;
        }
    }

    async fn pause_for_metered(&self) {
        self.interrupt_sharing();
        let mut taken: Vec<(String, RunningTaskEntry)> = Vec::new();
        let mut waiting: Vec<String> = Vec::new();
        {
            // A download leaves the registry and enters the list under one lock, so that a pause
            // by the user at the same moment comes either before or after both.
            let Ok(mut running) = self.running.lock() else {
                return;
            };
            if let Ok(mut queue) = self.pending_queue.lock() {
                queue.retain(|w| {
                    let keep = self.metered.is_overridden(&w.id);
                    if !keep {
                        waiting.push(w.id.clone());
                    }
                    keep
                });
            }
            let ids: Vec<String> = running
                .keys()
                .filter(|id| !self.metered.is_overridden(id))
                .cloned()
                .collect();
            for id in ids {
                if let Some(entry) = running.remove(&id) {
                    taken.push((id, entry));
                }
            }
            for id in taken.iter().map(|(id, _)| id).chain(&waiting) {
                self.metered.note_paused(id);
            }
        }
        if taken.is_empty() && waiting.is_empty() {
            return;
        }
        info!(
            running = taken.len(),
            queued = waiting.len(),
            "metered connection: pausing downloads"
        );
        // Saved first: after a crash from here on they are still resumed.
        self.save_metered().await;
        for (_, entry) in &taken {
            entry.pause_requested.store(true, Ordering::SeqCst);
            entry.cancel.cancel();
        }
        let mut finished = Vec::new();
        for (id, entry) in taken {
            let _ = tokio::time::timeout(Duration::from_secs(3), entry.handle).await;
            // The run that just ended may have put it in the line after a network failure.
            if self.remove_from_queue(&id) {
                waiting.push(id);
                continue;
            }
            let state = self.store.get_download(&id).await.map(|d| d.summary.state);
            if matches!(
                state,
                Ok(DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled)
            ) {
                finished.push(id);
            }
        }
        for id in waiting {
            if self
                .store
                .update_state(&id, DownloadState::Paused, false, None, None)
                .await
                .is_ok()
            {
                self.emit_state_change(&id, DownloadState::Queued, DownloadState::Paused);
            }
        }
        self.release_metered(finished.iter().map(String::as_str))
            .await;
    }

    async fn resume_after_metered(self: &Arc<Self>) {
        let ids: BTreeSet<String> = self.metered.paused();
        info!(
            downloads = ids.len(),
            "connection not metered: resuming downloads"
        );
        // Ids are UUIDv7, so this is the order in which the downloads were added.
        for id in ids {
            let paused = self
                .store
                .get_download(&id)
                .await
                .is_ok_and(|d| d.summary.state == DownloadState::Paused);
            // The user may have paused, resumed or removed it since the list was read.
            if self.metered.release(&id) && paused {
                // It may have to wait for its turn, also across a restart.
                if self
                    .store
                    .update_state(&id, DownloadState::Queued, false, None, None)
                    .await
                    .is_ok()
                {
                    self.emit_state_change(&id, DownloadState::Paused, DownloadState::Queued);
                }
                self.spawn_download_runner(id, false);
            }
        }
        // Last: after a crash before this point the same downloads are resumed again.
        self.save_metered().await;
    }

    pub(super) async fn kill_switch_is_tripped(&self) -> bool {
        let binding = self.transport.network_binding();
        if !binding.vpn_kill_switch || binding.bind_interface.is_none() {
            return false;
        }
        // Lists the network adapters, which may block.
        !matches!(
            tokio::task::spawn_blocking(move || binding.check_kill_switch()).await,
            Ok(Ok(()))
        )
    }

    // ----- `yt-dlp` jobs --------------------------------------------------------------------

    /// Runs `yt-dlp` for a stored request. Cancelling ends the whole process tree and removes the
    /// private folder it ran in before this returns.
    pub(super) async fn run_media_job(
        self: &Arc<Self>,
        id: &str,
        previous: DownloadState,
        request: &str,
        cancel: &CancellationToken,
        pause_requested: &AtomicBool,
    ) {
        if previous != DownloadState::Running {
            if self
                .store
                .update_state(id, DownloadState::Running, true, None, None)
                .await
                .is_err()
            {
                return;
            }
            self.emit_state_change(id, previous, DownloadState::Running);
        }
        let outcome = self.media_job(id, request, cancel).await;
        if cancel.is_cancelled() {
            // `pause_requested`: this task owns the `Paused` row; `cancel` and `delete` write
            // their own.
            if pause_requested.load(Ordering::SeqCst)
                && self
                    .store
                    .update_state(id, DownloadState::Paused, false, None, None)
                    .await
                    .is_ok()
            {
                self.emit_state_change(id, DownloadState::Running, DownloadState::Paused);
            }
            return;
        }
        match outcome {
            Ok(Some(done)) => {
                // The row had only a name of our own until now.
                if let Err(error) = self.store.record_place(id, &done.final_path).await {
                    warn!(download_id = %id, %error, "could not store the name of a video");
                }
                self.finish_protocol_job(id, Ok(done), cancel, pause_requested)
                    .await;
            }
            Ok(None) => {
                let _ = self
                    .store
                    .update_state(id, DownloadState::Completed, false, None, None)
                    .await;
                self.emit(DownloadEvent::StateChanged {
                    id: id.to_owned(),
                    from: DownloadState::Running,
                    to: DownloadState::Completed,
                    ts_ms: now_epoch_ms(),
                });
            }
            Err(message) => {
                self.fail_download(
                    id,
                    DownloadState::Running,
                    ErrorCode::InternalError,
                    message,
                    false,
                )
                .await;
            }
        }
    }

    /// Returns the file, unless `yt-dlp` did not say where it is.
    async fn media_job(
        &self,
        id: &str,
        request: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<ProtocolSuccess>, String> {
        let request: MediaEnqueueRequest =
            serde_json::from_str(request).map_err(|e| e.to_string())?;
        let folder = self.current_settings().default_dest_dir;
        let Some(Ok(_turn)) = cancel
            .run_until_cancelled(self.postproc.media_turns.acquire())
            .await
        else {
            return Ok(None);
        };
        let mut options = self
            .postproc
            .validate_media_enqueue(&request, &folder)
            .map_err(|e| e.envelope.error.message)?;
        let pacer = self.pacer_for(id);
        if cancel
            .run_until_cancelled(pacer.wait_while_on_hold())
            .await
            .is_none()
        {
            return Ok(None);
        }
        let rules = dm_net::GuardRules {
            allow_private_network: request.allow_private_network,
            pacer: Some(pacer),
        };
        let guard = self.postproc.guard(rules).await;
        let guard = guard.map_err(|e| e.envelope.error.message)?;
        options.proxy = Some(guard.url());
        let (lines, output) = tokio::sync::mpsc::channel::<String>(64);
        let follow = tokio::spawn(follow_ytdlp(output, self.reporter(id, 0)));
        run_ytdlp(
            &self.postproc.processor.sidecars,
            &options,
            cancel.clone(),
            lines,
        )
        .await
        .map_err(|e| e.to_string())?;
        let mut saved = follow.await.unwrap_or_default();
        let Some(path) = saved.pop() else {
            return Ok(None);
        };
        let digest = self.verifier.compute_digest(&path, ChecksumAlgo::Blake3);
        let Ok(hash_hex) = digest.await else {
            return Ok(None);
        };
        let final_path = path.to_string_lossy().into_owned();
        let size = tokio::task::spawn_blocking(move || path.metadata().map(|file| file.len()));
        let Ok(Ok(total_bytes)) = size.await else {
            return Ok(None);
        };
        // Those of a list, for example.
        let other_files = saved
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        Ok(Some(ProtocolSuccess {
            final_path,
            other_files,
            total_bytes,
            hash_hex,
        }))
    }
}

/// Reports the progress and returns the paths of the files that were saved.
async fn follow_ytdlp(
    mut output: tokio::sync::mpsc::Receiver<String>,
    report: Reporter,
) -> Vec<PathBuf> {
    let mut saved = Vec::new();
    // What the files before the current one had.
    let mut before = 0_u64;
    let mut current = 0_u64;
    while let Some(line) = output.recv().await {
        match parse_ytdlp_report(&line) {
            Some(YtDlpReport::Progress { done, total }) => {
                if done < current {
                    before = before.saturating_add(current);
                }
                current = done;
                let total = total.map(|total| before.saturating_add(total.max(done)));
                report.send(before.saturating_add(done), total, 1, false);
            }
            Some(YtDlpReport::Saved(path)) => saved.push(path),
            None => {}
        }
    }
    saved
}

/// Whether two spellings name one folder.
fn same_folder(a: &str, b: &str) -> bool {
    let trim = |s: &str| s.trim_end_matches(['/', '\\']).to_owned();
    if cfg!(windows) {
        trim(a).to_lowercase() == trim(b).to_lowercase()
    } else {
        trim(a) == trim(b)
    }
}
