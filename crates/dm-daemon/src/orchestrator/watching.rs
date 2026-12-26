//! Loads what appears in the watch folder of the settings: lists of links, torrent and metalink
//! files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dm_ipc::{ApiError, DaemonService as _};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    EnqueueRequest, MetalinkEnqueueRequest, PriorityMode, SettingsView, TorrentEnqueueRequest,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::{DaemonServiceAdapter, DownloadManager, same_folder};
use crate::watch_folder::{WatchItem, archive_processed_file, note_failure, scan_watch_dir};

pub(super) const WATCHED: &str = "the watch folder must not be a folder for downloads";

/// How often the folder is looked at.
const EVERY: Duration = Duration::from_secs(5);

/// The watch folder as it is stored. It is a folder of this computer, which only somebody at this
/// computer can choose.
pub(super) fn checked(raw: &str) -> Result<Option<String>, ApiError> {
    let refused = |why: &str| ApiError::bad_request(ErrorCode::InvalidUrl, why.to_owned());
    if dm_ipc::caller::is_remote() {
        return Err(refused("a watch folder cannot be set by a remote caller"));
    }
    let raw = raw.trim();
    let path = Path::new(raw);
    if raw.is_empty() {
        Ok(None)
    } else if path.is_absolute() && path.is_dir() {
        Ok(Some(raw.to_owned()))
    } else {
        Err(refused(
            "the watch folder must be an existing folder with an absolute path",
        ))
    }
}

/// A website can put any file in a folder for downloads, and must not start more of them with it.
pub(super) fn refuse_download_folder(settings: &SettingsView) -> Result<(), ApiError> {
    let place = |raw: &str| std::fs::canonicalize(raw).unwrap_or_else(|_| PathBuf::from(raw));
    let Some(watched) = settings.watch_dir.as_deref().map(place) else {
        return Ok(());
    };
    let downloads = [
        Some(settings.default_dest_dir.as_str()),
        settings.overflow_dir.as_deref(),
    ];
    if downloads
        .into_iter()
        .flatten()
        .any(|dir| place(dir) == watched)
    {
        return Err(ApiError::bad_request(ErrorCode::Conflict, WATCHED));
    }
    Ok(())
}

/// The settings as the caller may see them. Other computers do not learn the watch folder.
pub(super) fn shown(mut settings: SettingsView) -> SettingsView {
    if dm_ipc::caller::is_remote() {
        settings.watch_dir = None;
    }
    settings
}

impl DownloadManager {
    /// Files that land directly in `folder` would be loaded as if the user had put them there.
    pub(super) fn is_watched(&self, folder: &Path) -> bool {
        self.current_settings()
            .watch_dir
            .is_some_and(|watched| same_folder(folder, Path::new(&watched)))
    }

    /// For the folder that a request names.
    pub(super) fn refuse_watched(&self, folder: Option<&str>) -> Result<(), ApiError> {
        if folder.is_some_and(|folder| self.is_watched(Path::new(folder))) {
            return Err(ApiError::bad_request(ErrorCode::Conflict, WATCHED));
        }
        Ok(())
    }
}

/// Looks into the watch folder while there is one.
pub fn spawn_watcher(
    manager: Arc<DownloadManager>,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let service = DaemonServiceAdapter(manager);
        loop {
            let folder = service.0.current_settings().watch_dir;
            if let Some(folder) = &folder {
                service.import(Path::new(folder), &shutdown).await;
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = service.0.watch_wake.notified() => {}
                () = tokio::time::sleep(EVERY), if folder.is_some() => {}
            }
        }
    })
}

impl DaemonServiceAdapter {
    async fn import(&self, folder: &Path, shutdown: &CancellationToken) {
        let place = folder.to_owned();
        let found = tokio::task::spawn_blocking(move || scan_watch_dir(&place)).await;
        // A folder on a drive that is not there now comes back later.
        let Ok(Ok(items)) = found else {
            return;
        };
        for item in items {
            if shutdown.is_cancelled() {
                return;
            }
            let (WatchItem::Urls { source, .. }
            | WatchItem::Torrent { source, .. }
            | WatchItem::Metalink { source, .. }) = &item;
            // First: a file that stays would be loaded again and again.
            if let Err(error) = archive_processed_file(folder, source) {
                warn!(%error, "a file in the watch folder cannot be moved, so it is not loaded");
                continue;
            }
            let name = source.file_name().unwrap_or_default().to_os_string();
            let (added, failed) = self.load(item).await;
            info!(
                added,
                failed = failed.len(),
                "loaded a file from the watch folder"
            );
            if !failed.is_empty()
                && let Err(error) = note_failure(folder, Path::new(&name), &failed)
            {
                warn!(%error, "could not write down what the watch folder did not load");
            }
        }
    }

    /// Returns how many downloads were added, and one line for everything that was not.
    async fn load(&self, item: WatchItem) -> (usize, Vec<String>) {
        let why = |error: ApiError| error.envelope.error.message;
        let dest_dir = Some(self.0.current_settings().default_dest_dir);
        let one = match item {
            WatchItem::Urls { list, .. } => {
                let mut failed = Vec::new();
                let all = list.urls.len();
                for url in list.urls {
                    if let Err(error) = self.enqueue(plain_request(url.clone())).await {
                        failed.push(format!("# {}\n{url}", why(error)));
                    }
                }
                let added = all - failed.len();
                if !list.left_out.is_empty() {
                    failed.push("# Too many links for one file:".to_owned());
                    failed.extend(list.left_out);
                }
                return (added, failed);
            }
            WatchItem::Torrent { bytes, .. } => {
                let request = TorrentEnqueueRequest {
                    magnet_or_torrent_b64: dm_net::proxy::encode_base64(&bytes),
                    dest_dir,
                    selected_files: None,
                    seed_ratio: 0.0,
                    allow_lan_peers: false,
                    allow_private_network: false,
                };
                self.enqueue_torrent(request).await
            }
            WatchItem::Metalink { bytes, .. } => {
                let request = MetalinkEnqueueRequest {
                    xml_or_url: String::from_utf8_lossy(&bytes).into_owned(),
                    dest_dir,
                    allow_private_network: false,
                };
                self.enqueue_metalink(request).await
            }
        };
        match one {
            Ok(_) => (1, Vec::new()),
            Err(error) => (0, vec![format!("# {}", why(error))]),
        }
    }
}

fn plain_request(url: String) -> EnqueueRequest {
    EnqueueRequest {
        url,
        referrer_url: None,
        source_title: None,
        headers: BTreeMap::new(),
        dest_dir: None,
        filename: None,
        priority_mode: PriorityMode::default(),
        expected_checksum: None,
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: false,
        start_paused: false,
        tags: Vec::new(),
        notes: None,
        allowed_hosts: None,
        idempotency_key: None,
        scheme: dm_protocol::v1::SchemeOptions::default(),
    }
}
