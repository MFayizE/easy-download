//! What torrents do beside loading their bytes: they fetch the details of a magnet link first, and
//! they are shared when the user wants it.
//!
//! A complete torrent is shared by a task of its own. It takes no place in the line, and the
//! computer may go to sleep meanwhile. What was uploaded is stored, so that a restart goes on.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use dm_core::traits::MetadataStore as _;
use dm_db::SqliteStore;
use dm_ipc::ApiError;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    DownloadEvent, DownloadState, DownloadSummary, MeteredStatus, TorrentActivity, TorrentStatus,
};
use dm_protocols::torrent::{
    ShareEnd, TorrentEngine, TorrentEngineError, TorrentMetadata, TorrentPhase, build_layout,
    goal_of_ratio, parse_torrent_bytes,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::{DownloadManager, db_to_api_error, now_epoch_ms};
use crate::protocols_api::{
    News, ProtocolFailure, ProtocolJob, TORRENT_ORIGIN, TorrentRun, inner_folders,
};
use crate::resume::{self, ResumeDescriptor, ResumeKind};

/// Settings key: ratio and uploaded bytes of torrents (JSON object by download).
const SHARES_KEY: &str = "torrent_shares_v1";
/// More than anybody means.
const MAX_RATIO: f64 = 1000.0;
/// A crash forgets at most the uploads of this time.
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// While the VPN is away or the connection is metered, and after an error.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// After a change of the network settings.
const SOON: Duration = Duration::from_secs(1);

/// What the user chose for a torrent, and what became of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Share {
    ratio: f64,
    /// Of all earlier runs.
    uploaded: u64,
    /// Size of the selected files, once they are complete.
    #[serde(default)]
    size: u64,
    /// It is complete and shared, now or as soon as it can be.
    #[serde(default)]
    on: bool,
    /// Size and time of each file when all bytes were checked the last time.
    #[serde(default)]
    checked: Vec<(u64, u64)>,
}

struct Task {
    stop: CancellationToken,
    /// Ends only the current run; another one starts soon.
    run: Arc<Mutex<CancellationToken>>,
    handle: JoinHandle<()>,
}

pub(super) struct Shares {
    state: Mutex<BTreeMap<String, Share>>,
    tasks: Mutex<HashMap<String, Task>>,
    /// Those that "Pause all" holds back until "Resume all".
    held: Mutex<HashSet<String>>,
    /// Orders the writes of `state`.
    saving: tokio::sync::Mutex<()>,
    /// Reading all bytes of a torrent keeps a disk busy, so they do it one after the other.
    checking: tokio::sync::Semaphore,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shares {
    pub(super) async fn load(store: &SqliteStore) -> Self {
        let stored = store.get_setting(SHARES_KEY).await.ok().flatten();
        let state = stored.and_then(|json| serde_json::from_str(&json).ok());
        Self {
            state: Mutex::new(state.unwrap_or_default()),
            tasks: Mutex::default(),
            held: Mutex::default(),
            saving: tokio::sync::Mutex::default(),
            checking: tokio::sync::Semaphore::new(1),
        }
    }

    fn get(&self, id: &str) -> Share {
        locked(&self.state).get(id).cloned().unwrap_or_default()
    }

    fn change(&self, id: &str, change: impl FnOnce(&mut Share)) {
        change(locked(&self.state).entry(id.to_owned()).or_default());
    }

    fn is_on(&self, id: &str) -> bool {
        locked(&self.state).get(id).is_some_and(|share| share.on)
    }

    fn is_held(&self, id: &str) -> bool {
        locked(&self.held).contains(id)
    }

    fn all_on(&self) -> Vec<String> {
        let state = locked(&self.state);
        let on = state.iter().filter(|(_, share)| share.on);
        on.map(|(id, _)| id.clone()).collect()
    }
}

pub(super) fn checked_ratio(ratio: f64) -> Result<f64, ApiError> {
    if ratio.is_finite() && (0.0..=MAX_RATIO).contains(&ratio) {
        return Ok(ratio);
    }
    Err(ApiError::bad_request(
        ErrorCode::InvalidUrl,
        format!("seed_ratio must be a number from 0 to {MAX_RATIO}"),
    ))
}

/// The selected files of a complete torrent, by their index in it.
fn landed_files(
    meta: &TorrentMetadata,
    desc: &ResumeDescriptor,
    final_path: Option<&str>,
) -> Option<Vec<(usize, PathBuf)>> {
    let folder = Path::new(&desc.dest_dir);
    let layout = build_layout(meta, folder, desc.selected_files.as_deref()).ok()?;
    let selected = layout.files.into_iter().filter(|file| file.selected);
    let mut files: Vec<_> = selected.map(|file| (file.index, file.final_path)).collect();
    // A single file may have got another place after the download.
    if let ([(_, path)], Some(place)) = (files.as_mut_slice(), final_path) {
        *path = PathBuf::from(place);
    }
    Some(files)
}

/// Size and time of each file. `None` when one of them is gone.
fn looks(files: &[(usize, PathBuf)]) -> Option<Vec<(u64, u64)>> {
    let look = |(_, path): &(usize, PathBuf)| {
        let meta = std::fs::metadata(path).ok()?;
        let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some((meta.len(), u64::try_from(time.as_millis()).ok()?))
    };
    files.iter().map(look).collect()
}

/// How a run of the sharing ended.
enum Ended {
    /// There is nothing more to do.
    Over(String),
    /// The network or its rules have changed, or the user stopped it.
    Stopped,
    Later(String),
}

impl DownloadManager {
    // ----- Details of a magnet link --------------------------------------------------------------

    /// What earlier runs of a torrent mean for the next one.
    pub(super) fn torrent_run(&self, id: &str, restart_from_zero: bool) -> TorrentRun {
        let share = self.shares.get(id);
        TorrentRun {
            seed_ratio: share.ratio,
            uploaded_before: share.uploaded,
            peers: Vec::new(),
            restart_from_zero,
        }
    }

    /// Fetches the details behind a magnet link, and then loads the torrent.
    pub(super) fn magnet_job(
        self: &Arc<Self>,
        id: &str,
        desc: ResumeDescriptor,
        link: Vec<u8>,
        restart_from_zero: bool,
    ) -> ProtocolJob {
        let (mgr, id) = (Arc::clone(self), id.to_owned());
        Box::new(move |access| {
            Box::pin(async move {
                let details = mgr
                    .protocols
                    .torrent_details(&id, &desc, &link, &access)
                    .await?;
                let desc = mgr.keep_details(&id, desc, &details.torrent).await?;
                (access.changed)();
                let run = TorrentRun {
                    peers: details.peers,
                    ..mgr.torrent_run(&id, restart_from_zero)
                };
                let origin = String::new();
                let job = mgr.protocols.job_from_descriptor(
                    &id,
                    &desc,
                    Some(&details.torrent),
                    &origin,
                    &run,
                )?;
                job(access).await
            })
        })
    }

    /// From here on the download is like one from a `.torrent` file.
    async fn keep_details(
        &self,
        id: &str,
        mut desc: ResumeDescriptor,
        torrent: &[u8],
    ) -> Result<ResumeDescriptor, ProtocolFailure> {
        let failed = |code, message: &dyn std::fmt::Display| ProtocolFailure {
            code,
            message: message.to_string(),
            retry: false,
        };
        let internal = |e: &dyn std::fmt::Display| failed(ErrorCode::InternalError, e);
        let meta = parse_torrent_bytes(torrent).map_err(|e| internal(&e))?;
        let folder = Path::new(&desc.dest_dir);
        let mut inner = inner_folders(&meta).into_iter();
        if inner.any(|inner| self.is_watched(&folder.join(inner))) {
            return Err(failed(ErrorCode::Conflict, &super::watching::WATCHED));
        }
        desc.is_magnet = false;
        self.protocols
            .persist_resume(&self.store, id, desc.clone(), Some(torrent))
            .await
            .map_err(|e| internal(&e.envelope.error.message))?;
        resume::scrub_magnet(self.protocols.resume_dir(), id);
        self.store
            .record_name(id, &meta.name, &meta.name, meta.total_length)
            .await
            .map_err(|e| internal(&e))?;
        Ok(desc)
    }

    // ----- Rows ----------------------------------------------------------------------------------

    /// Fills in what the torrents among `rows` do now.
    pub(super) fn add_torrents(&self, rows: &mut [DownloadSummary]) {
        let torrents = rows
            .iter_mut()
            .filter(|row| row.original_url.starts_with(TORRENT_ORIGIN));
        for row in torrents {
            let share = self.shares.get(&row.id);
            let runs = matches!(row.state, DownloadState::Running | DownloadState::Probing);
            let live = self.protocols.with_peer_snapshot(&row.id, |now| {
                (now.phase, now.connected, now.uploaded_bytes)
            });
            let live = live.filter(|_| runs || share.on);
            let (phase, connected, uploaded) = live.unwrap_or_default();
            let activity = match (row.state, phase) {
                (DownloadState::Completed, _) if share.on && !self.shares.is_held(&row.id) => {
                    TorrentActivity::Sharing
                }
                _ if !runs => TorrentActivity::Idle,
                (_, TorrentPhase::LookingForPeers) => TorrentActivity::LookingForPeers,
                (_, TorrentPhase::FetchingDetails) => TorrentActivity::FetchingDetails,
                _ => TorrentActivity::Downloading,
            };
            let size = if share.size > 0 {
                share.size
            } else {
                row.total_bytes.unwrap_or(0)
            };
            row.torrent = Some(TorrentStatus {
                activity,
                connected,
                uploaded_bytes: share.uploaded.saturating_add(uploaded),
                share_goal_bytes: goal_of_ratio(share.ratio, size),
            });
        }
    }

    /// A row in `state` has something new that no other event names.
    pub(super) fn tell(&self, id: &str, state: DownloadState) {
        self.emit(DownloadEvent::StateChanged {
            id: id.to_owned(),
            from: state,
            to: state,
            ts_ms: now_epoch_ms(),
        });
    }

    // ----- Sharing -------------------------------------------------------------------------------

    async fn save_shares(&self) -> Result<(), ApiError> {
        let _order = self.shares.saving.lock().await;
        let mut shares = locked(&self.shares.state).clone();
        for (id, share) in &mut shares {
            let live = self
                .protocols
                .with_peer_snapshot(id, |now| now.uploaded_bytes);
            share.uploaded = share.uploaded.saturating_add(live.unwrap_or(0));
        }
        let json = serde_json::to_string(&shares).map_err(|e| ApiError::internal(e.to_string()))?;
        self.store
            .set_setting(SHARES_KEY, json)
            .await
            .map_err(db_to_api_error)
    }

    async fn note_shares(&self) {
        if let Err(error) = self.save_shares().await {
            warn!(error = %error.envelope.error.message, "could not store what was uploaded");
        }
    }

    /// Counts what the run that just ended has uploaded. Its view of the peers is gone after that.
    pub(super) async fn count_uploads(&self, id: &str) {
        let uploaded = self
            .protocols
            .with_peer_snapshot(id, |now| now.uploaded_bytes)
            .unwrap_or(0);
        self.protocols.forget_peer_snapshot(id);
        if uploaded > 0 {
            self.shares.change(id, |share| {
                share.uploaded = share.uploaded.saturating_add(uploaded);
            });
            self.note_shares().await;
        }
    }

    /// The choice of the user for a torrent that is not complete.
    pub(super) async fn set_share_ratio(&self, id: &str, ratio: f64) -> Result<(), ApiError> {
        let ratio = checked_ratio(ratio)?;
        self.refuse_other_than_torrent(id).await?;
        self.shares.change(id, |share| share.ratio = ratio);
        self.save_shares().await
    }

    async fn refuse_other_than_torrent(&self, id: &str) -> Result<(), ApiError> {
        let scheme = self.store.get_download_scheme(id).await;
        let scheme = scheme.map_err(db_to_api_error)?.unwrap_or_default();
        if ResumeKind::from_scheme(&scheme) == Some(ResumeKind::Torrent) {
            return Ok(());
        }
        Err(ApiError::conflict(
            ErrorCode::Conflict,
            "only torrents can be shared",
        ))
    }

    /// Shares a complete torrent up to `ratio`, or ends its sharing with `0`.
    pub(super) async fn share(
        self: &Arc<Self>,
        row: &DownloadSummary,
        ratio: f64,
    ) -> Result<(), ApiError> {
        let id = row.id.as_str();
        let ratio = checked_ratio(ratio)?;
        self.refuse_other_than_torrent(id).await?;
        if ratio == 0.0 {
            return self.stop_sharing(id).await;
        }
        let refused = |message: &str| ApiError::conflict(ErrorCode::Conflict, message);
        // Older versions did not keep it.
        if resume::load(&self.store, self.protocols.resume_dir(), id)
            .await
            .is_err()
        {
            return Err(refused("add this torrent once more to share it"));
        }
        self.end_share_task(id).await;
        let before = self.shares.get(id);
        let size = row.total_bytes.unwrap_or(before.size);
        if goal_of_ratio(ratio, size) <= before.uploaded {
            if before.on {
                self.start_sharing(id);
            }
            return Err(refused("it was shared that much already"));
        }
        locked(&self.shares.held).remove(id);
        self.shares.change(id, |share| {
            share.ratio = ratio;
            share.size = size;
            share.on = true;
        });
        self.save_shares().await?;
        self.start_sharing(id);
        self.tell(id, DownloadState::Completed);
        Ok(())
    }

    pub(super) async fn stop_sharing(&self, id: &str) -> Result<(), ApiError> {
        if !self.shares.is_on(id) {
            return Ok(());
        }
        self.shares.change(id, |share| share.on = false);
        self.end_share_task(id).await;
        self.save_shares().await?;
        self.tell(id, DownloadState::Completed);
        Ok(())
    }

    /// The files of a torrent are whole. Called before the row is `Completed`.
    pub(super) async fn torrent_is_complete(&self, id: &str, size: u64) {
        let share = self.shares.get(id);
        if goal_of_ratio(share.ratio, size) <= share.uploaded {
            return;
        }
        self.shares.change(id, |share| {
            share.size = size;
            share.on = true;
        });
        self.note_shares().await;
    }

    /// Goes on with what was shared when the daemon ended.
    pub fn continue_sharing(self: &Arc<Self>) {
        for id in self.shares.all_on() {
            self.start_sharing(&id);
        }
    }

    /// "Pause all" and "Resume all" also count for what is shared. A restart shares it again.
    pub(super) fn hold_sharing(&self, hold: bool) {
        let on = self.shares.all_on();
        {
            let mut waiting = locked(&self.shares.held);
            waiting.clear();
            if hold {
                waiting.extend(on.iter().cloned());
            }
        }
        self.interrupt_sharing();
        for id in on {
            self.tell(&id, DownloadState::Completed);
        }
    }

    /// Starts the task of a torrent that is [`Share::on`]. Does nothing while one runs.
    pub(super) fn start_sharing(self: &Arc<Self>, id: &str) {
        if !self.shares.is_on(id) {
            return;
        }
        let mut tasks = locked(&self.shares.tasks);
        if tasks.get(id).is_some_and(|task| !task.handle.is_finished()) {
            return;
        }
        let stop = self.shutdown_token.child_token();
        let run = Arc::new(Mutex::new(stop.child_token()));
        let work = Arc::clone(self).keep_sharing(id.to_owned(), stop.clone(), Arc::clone(&run));
        let handle = tokio::spawn(work);
        tasks.insert(id.to_owned(), Task { stop, run, handle });
    }

    /// Ends the task of a torrent, so that nothing has its files open any more.
    pub(super) async fn end_share_task(&self, id: &str) {
        let task = locked(&self.shares.tasks).remove(id);
        if let Some(task) = task {
            task.stop.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(5), task.handle).await;
        }
    }

    /// Ends the current runs: the network or its rules have changed. They start again when they
    /// may.
    pub(super) fn interrupt_sharing(&self) {
        for task in locked(&self.shares.tasks).values() {
            locked(&task.run).cancel();
        }
    }

    /// The tasks end with the token of the shutdown. The caller waits for them.
    pub(super) fn leave_sharing(&self) -> Vec<JoinHandle<()>> {
        let tasks = std::mem::take(&mut *locked(&self.shares.tasks));
        tasks.into_values().map(|task| task.handle).collect()
    }

    pub(super) async fn forget_share(&self, id: &str) {
        locked(&self.shares.held).remove(id);
        if locked(&self.shares.state).remove(id).is_some() {
            self.note_shares().await;
        }
    }

    async fn may_share(&self, id: &str) -> bool {
        if self.shares.is_held(id) {
            return false;
        }
        let metered = self.current_settings().pause_on_metered
            && self.metered.status() == MeteredStatus::Metered;
        !metered && !self.kill_switch_is_tripped().await
    }

    async fn keep_sharing(
        self: Arc<Self>,
        id: String,
        stop: CancellationToken,
        run: Arc<Mutex<CancellationToken>>,
    ) {
        let mut waits_for = String::new();
        loop {
            let cancel = stop.child_token();
            *locked(&run) = cancel.clone();
            let ended = if self.may_share(&id).await {
                self.share_once(&id, &cancel).await
            } else {
                Ended::Later("not allowed now".to_owned())
            };
            let pause = match ended {
                // Stopped while it waited: the next look decides.
                _ if cancel.is_cancelled() => SOON,
                Ended::Over(why) => {
                    info!(download_id = %id, %why, "the sharing is over");
                    self.shares.change(&id, |share| share.on = false);
                    self.note_shares().await;
                    self.tell(&id, DownloadState::Completed);
                    return;
                }
                Ended::Stopped => SOON,
                Ended::Later(why) => {
                    // It may wait for days.
                    if why != waits_for {
                        info!(download_id = %id, %why, "the sharing goes on later");
                        waits_for = why;
                    }
                    LOOK_AGAIN
                }
            };
            // Another change of the rules ends the wait too.
            let wait = async {
                tokio::select! {
                    () = tokio::time::sleep(pause) => {}
                    () = cancel.cancelled(), if !cancel.is_cancelled() => {}
                }
            };
            tokio::select! {
                () = stop.cancelled() => return,
                () = wait => {}
            }
        }
    }

    async fn share_once(&self, id: &str, cancel: &CancellationToken) -> Ended {
        let gone = |what: &dyn std::fmt::Display| Ended::Over(what.to_string());
        let loaded = resume::load(&self.store, self.protocols.resume_dir(), id).await;
        let (desc, torrent) = match loaded {
            Ok((desc, Some(torrent))) if !desc.is_magnet => (desc, torrent),
            Ok(_) => return gone(&"the torrent is not known"),
            Err(error) => return gone(&error),
        };
        let row = match self.store.get_download(id).await {
            Ok(row) => row.summary,
            Err(error) => return gone(&error),
        };
        let meta = match parse_torrent_bytes(&torrent) {
            Ok(meta) => meta,
            Err(error) => return gone(&error),
        };
        let files = landed_files(&meta, &desc, row.final_path.as_deref());
        let (Some(files), share) = (files, self.shares.get(id)) else {
            return gone(&"the folder cannot be used");
        };
        let Some(look) = looks(&files) else {
            return gone(&"a file is gone");
        };
        let mut cfg = self
            .protocols
            .torrent_config(&desc, &self.torrent_run(id, false));
        cfg.files_checked = share.checked == look;
        let mut turn = None;
        if !cfg.files_checked {
            tokio::select! {
                () = cancel.cancelled() => return Ended::Stopped,
                permit = self.shares.checking.acquire() => turn = permit.ok(),
            }
        }

        let snapshot = self.protocols.register_peer_snapshot(id);
        let mut seen = snapshot.subscribe();
        cfg.snapshot = Some(snapshot);
        let engine = TorrentEngine::new(self.transport.paced_by(self.pacer_for(id)));
        let work = engine.share(&meta, &files, &cfg, cancel.clone());
        tokio::pin!(work);
        let mut news = News::default();
        let mut saved = Instant::now();
        let report = loop {
            tokio::select! {
                report = &mut work => break report,
                Ok(()) = seen.changed() => {
                    let tell = news.is_new(&seen.borrow_and_update());
                    // The first view comes when the files are checked.
                    if turn.take().is_some() {
                        self.shares.change(id, |share| share.checked.clone_from(&look));
                    }
                    if tell {
                        self.tell(id, DownloadState::Completed);
                    }
                    if saved.elapsed() >= SAVE_EVERY {
                        saved = Instant::now();
                        self.note_shares().await;
                    }
                }
            }
        };
        self.count_uploads(id).await;
        match report {
            Ok(report) => match report.reason {
                ShareEnd::Stopped => Ended::Stopped,
                ShareEnd::RatioReached => gone(&"the ratio is reached"),
                ShareEnd::FilesChanged => gone(&"a file has changed"),
                ShareEnd::NoPeers => gone(&"nobody can be found"),
            },
            Err(TorrentEngineError::Cancelled) => Ended::Stopped,
            Err(error @ (TorrentEngineError::Metadata(_) | TorrentEngineError::Io(_))) => {
                gone(&error)
            }
            Err(error) => Ended::Later(error.to_string()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_ratio_is_a_sensible_number() {
        for right in [0.0, 0.5, 1.0, MAX_RATIO] {
            assert!(checked_ratio(right).is_ok());
        }
        for wrong in [-1.0, f64::NAN, f64::INFINITY, MAX_RATIO + 1.0] {
            assert!(checked_ratio(wrong).is_err());
        }
    }

    #[test]
    fn a_changed_or_missing_file_looks_different() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        std::fs::write(&path, b"one").unwrap();
        let files = vec![(0, path.clone())];
        let before = looks(&files).unwrap();
        assert_eq!(looks(&files).unwrap(), before);
        std::fs::write(&path, b"three").unwrap();
        assert_ne!(looks(&files).unwrap(), before);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(looks(&files), None);
    }
}
