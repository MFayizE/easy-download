//! Torrents: from a `.torrent` file or a magnet link to a running transfer.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dm_core::sanitize::sanitize_filename;
use dm_core::traits::MetadataStore as _;
use dm_db::{NewDownloadRecord, SqliteStore};
use dm_ipc::ApiError;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadState, EnqueueResponse, PriorityMode, TorrentEnqueueRequest};
use dm_protocols::torrent::{
    PeerSnapshot, TorrentDetails, TorrentDownloadConfig, TorrentEngine, TorrentEngineError,
    TorrentMetadata, TorrentNetworkPolicy, TorrentPhase, build_layout, parse_magnet_uri,
    parse_torrent_bytes,
};
use tokio::sync::watch;
use uuid::Uuid;

use super::{
    DaemonProtocols, JobAccess, MAX_TORRENT_B64_BYTES, ProtocolFailure, ProtocolJob,
    ProtocolSuccess, decode_base64_std,
};
use crate::resume::{ResumeDescriptor, ResumeKind};

/// Every torrent has an address that starts like this, with its hash. There is no such server.
pub const TORRENT_ORIGIN: &str = "https://torrent.local/";
/// The smallest time between two looks at new numbers of peers and uploads.
const NEWS_EVERY: Duration = Duration::from_secs(5);

pub(super) fn torrent_failure(e: &TorrentEngineError) -> ProtocolFailure {
    let code = match e {
        TorrentEngineError::KillSwitch(_) => ErrorCode::VpnKillSwitchTriggered,
        _ => ErrorCode::InternalError,
    };
    ProtocolFailure::new(code, e)
}

#[allow(clippy::needless_pass_by_value)] // fits `map_err`
fn invalid(message: impl ToString) -> ApiError {
    ApiError::bad_request(ErrorCode::InvalidUrl, message.to_string())
}

/// The folders that the torrent makes inside its own one.
pub fn inner_folders(meta: &TorrentMetadata) -> BTreeSet<PathBuf> {
    let parents = meta.files.iter().filter_map(|file| {
        let (_, folders) = file.segments.split_last()?;
        Some(folders.iter().collect())
    });
    parents.collect()
}

/// A torrent that is not in the list yet.
pub struct NewTorrent {
    name: String,
    origin: String,
    /// Not known yet behind a magnet link.
    meta: Option<TorrentMetadata>,
    payload: Vec<u8>,
}

impl NewTorrent {
    /// From a `magnet:` link, or a `.torrent` file in Base64.
    fn read(input: &str) -> Result<Self, ApiError> {
        // Bound the payload BEFORE any decode buffer is allocated.
        if input.len() > MAX_TORRENT_B64_BYTES {
            return Err(ApiError::bad_request(
                ErrorCode::PayloadTooLarge,
                format!("torrent payload exceeds {MAX_TORRENT_B64_BYTES} bytes"),
            ));
        }
        let input = input.trim();
        let scheme = input.get(..7).unwrap_or_default();
        if scheme.eq_ignore_ascii_case("magnet:") {
            return Self::from_payload(input.as_bytes().to_vec(), true);
        }
        let raw =
            decode_base64_std(input).ok_or_else(|| invalid("invalid base64 .torrent payload"))?;
        Self::from_payload(raw, false)
    }

    /// From the data that a [`ResumeDescriptor`] keeps.
    pub fn from_payload(payload: Vec<u8>, is_magnet: bool) -> Result<Self, ApiError> {
        if !is_magnet {
            let meta = parse_torrent_bytes(&payload).map_err(invalid)?;
            return Ok(Self {
                name: meta.name.clone(),
                origin: format!("{TORRENT_ORIGIN}{}", meta.info_hash_hex()),
                meta: Some(meta),
                payload,
            });
        }
        let link = std::str::from_utf8(&payload).map_err(invalid)?;
        let magnet = parse_magnet_uri(link).map_err(invalid)?;
        let hash = magnet.info_hash_v1.ok_or_else(|| {
            invalid("this magnet link has only a hash of BitTorrent v2, which is not supported")
        })?;
        let hash = dm_storage::encode_hex_lower(&hash);
        let name = magnet.display_name.as_deref().map(sanitize_filename);
        Ok(Self {
            name: name.unwrap_or_else(|| format!("Torrent {}", hash.get(..8).unwrap_or(&hash))),
            origin: format!("{TORRENT_ORIGIN}{hash}"),
            meta: None,
            payload,
        })
    }
}

/// How a torrent is loaded.
pub struct TorrentChoice {
    pub dest_dir: PathBuf,
    pub selected_files: Option<Vec<usize>>,
    pub allow_lan_peers: bool,
    pub allow_private_network: bool,
}

/// What earlier runs and the user's choice mean for a run.
#[derive(Debug, Clone, Default)]
pub struct TorrentRun {
    pub seed_ratio: f64,
    pub uploaded_before: u64,
    /// Peers that had the details of a magnet link.
    pub peers: Vec<SocketAddr>,
    pub restart_from_zero: bool,
}

/// Says when a row should be read again because a torrent does something else.
#[derive(Default)]
pub struct News {
    last: Option<(Instant, TorrentPhase, u32, u64)>,
}

impl News {
    pub fn is_new(&mut self, now: &PeerSnapshot) -> bool {
        let new = match self.last {
            Some((_, phase, ..)) if phase != now.phase => true,
            Some((at, _, connected, uploaded)) => {
                (connected, uploaded) != (now.connected, now.uploaded_bytes)
                    && at.elapsed() >= NEWS_EVERY
            }
            None => now.phase != TorrentPhase::default(),
        };
        if new || self.last.is_none() {
            self.last = Some((Instant::now(), now.phase, now.connected, now.uploaded_bytes));
        }
        new
    }
}

/// Waits for `work`, and meanwhile says how far it is.
async fn followed<T>(
    work: impl Future<Output = T>,
    mut seen: watch::Receiver<PeerSnapshot>,
    access: &JobAccess,
) -> T {
    tokio::pin!(work);
    let mut news = News::default();
    loop {
        tokio::select! {
            done = &mut work => return done,
            Ok(()) = seen.changed() => {
                let (done, total, tell) = {
                    let now = seen.borrow_and_update();
                    (now.verified_bytes, now.total_bytes, news.is_new(&now))
                };
                if total > 0 {
                    (access.progress)(done, Some(total));
                }
                if tell {
                    (access.changed)();
                }
            }
        }
    }
}

impl DaemonProtocols {
    pub async fn enqueue_torrent(
        &self,
        store: &Arc<SqliteStore>,
        req: TorrentEnqueueRequest,
        is_watched: impl Fn(&Path) -> bool + Send,
    ) -> Result<EnqueueResponse, ApiError> {
        let torrent = NewTorrent::read(&req.magnet_or_torrent_b64)?;
        let dest_dir = req.dest_dir.filter(|s| !s.trim().is_empty());
        let choice = TorrentChoice {
            dest_dir: dest_dir.map_or_else(|| self.default_dest_dir.clone(), PathBuf::from),
            selected_files: req.selected_files,
            allow_lan_peers: req.allow_lan_peers,
            allow_private_network: req.allow_private_network,
        };
        self.add_torrent(store, torrent, choice, is_watched).await
    }

    pub async fn add_torrent(
        &self,
        store: &Arc<SqliteStore>,
        torrent: NewTorrent,
        choice: TorrentChoice,
        is_watched: impl Fn(&Path) -> bool + Send,
    ) -> Result<EnqueueResponse, ApiError> {
        let dest_dir = choice.dest_dir;
        if let Some(meta) = &torrent.meta {
            // The torrent names folders of its own, which can lead into the watch folder.
            let mut inner = inner_folders(meta).into_iter();
            if inner.any(|inner| is_watched(&dest_dir.join(inner))) {
                return Err(ApiError::bad_request(
                    ErrorCode::Conflict,
                    "the watch folder must not be a folder for downloads",
                ));
            }
            refuse_existing(meta, &dest_dir, choice.selected_files.as_deref())
                .map_err(|refused| ApiError::conflict(refused.code, refused.message))?;
        }
        self.refuse_twice(store, &torrent.origin, &dest_dir).await?;
        let id = Uuid::now_v7().to_string();
        let mut desc = ResumeDescriptor::new(ResumeKind::Torrent, &dest_dir);
        desc.allow_private_network = choice.allow_private_network;
        desc.allow_lan_peers = choice.allow_lan_peers;
        desc.selected_files = choice.selected_files;
        desc.is_magnet = torrent.meta.is_none();
        self.persist_resume(store, &id, desc, Some(&torrent.payload))
            .await?;

        let row = NewDownloadRecord {
            id: Some(id.clone()),
            state: DownloadState::Queued,
            scheme: "torrent".to_owned(),
            original_url: torrent.origin,
            referrer_url: None,
            source_title: Some(torrent.name.clone()),
            filename: torrent.name,
            dest_dir: dest_dir.to_string_lossy().into_owned(),
            final_path: None,
            temp_path: None,
            total_bytes: torrent.meta.map(|meta| meta.total_length),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            category: "torrent".to_owned(),
            tags: vec!["torrent".to_owned()],
            notes: String::new(),
        };
        if let Err(e) = store.insert_download(row).await {
            self.scrub_resume(store, &id).await;
            return Err(ApiError::internal(e.to_string()));
        }
        Ok(EnqueueResponse {
            id,
            state: DownloadState::Queued,
            dedup_warning: None,
        })
    }

    /// Two transfers of one torrent would write to the same partial files.
    async fn refuse_twice(
        &self,
        store: &SqliteStore,
        origin: &str,
        dest_dir: &Path,
    ) -> Result<(), ApiError> {
        let same = store.find_dedup_match(Some(origin), None).await;
        let Ok(Some(same)) = same else {
            return Ok(());
        };
        let Ok(other) = store.get_download(&same.existing_id).await else {
            return Ok(());
        };
        let ended = matches!(
            other.summary.state,
            DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled
        );
        if !ended && Path::new(&other.summary.dest_dir) == dest_dir {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "this torrent is in the list already",
            ));
        }
        Ok(())
    }

    /// The settings of a run, with the network settings of now: a kill switch or a proxy that came
    /// after the start of the download counts.
    pub fn torrent_config(
        &self,
        desc: &ResumeDescriptor,
        run: &TorrentRun,
    ) -> TorrentDownloadConfig {
        let network = self.current_settings();
        TorrentDownloadConfig {
            selected_files: desc.selected_files.clone(),
            seed_ratio: run.seed_ratio,
            uploaded_before: run.uploaded_before,
            extra_peers: run.peers.clone(),
            network: TorrentNetworkPolicy {
                bind_interface: network.bind_interface,
                vpn_kill_switch: network.vpn_kill_switch,
                allow_private_network: desc.allow_private_network,
                allow_lan_peers: desc.allow_lan_peers,
                enable_dht: !network.no_dht,
                proxy: self.transport.proxy().map(|proxy| (*proxy).clone()),
                ..TorrentNetworkPolicy::default()
            },
            resume: !run.restart_from_zero,
            ..TorrentDownloadConfig::default()
        }
    }

    pub(super) fn torrent_job(
        &self,
        id: &str,
        meta: TorrentMetadata,
        desc: &ResumeDescriptor,
        run: &TorrentRun,
    ) -> ProtocolJob {
        let mut cfg = self.torrent_config(desc, run);
        let snapshot = self.register_peer_snapshot(id);
        let seen = snapshot.subscribe();
        cfg.snapshot = Some(snapshot);
        let dest_dir = PathBuf::from(&desc.dest_dir);
        let transport = Arc::clone(&self.transport);
        Box::new(move |access| {
            Box::pin(async move {
                refuse_existing(&meta, &dest_dir, cfg.selected_files.as_deref())?;
                let engine = TorrentEngine::new(transport.paced_by(Arc::clone(&access.pacer)));
                let work = engine.download(&meta, &dest_dir, cfg, access.cancel.clone());
                let report = followed(work, seen, &access)
                    .await
                    .map_err(|e| torrent_failure(&e))?;
                // Landed sizes (not wire counters): a resumed transfer re-uses staged pieces.
                let landed_bytes = report
                    .landed_files
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok())
                    .fold(0u64, |acc, m| acc.saturating_add(m.len()));
                let mut paths = report
                    .landed_files
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned());
                Ok(ProtocolSuccess {
                    final_path: paths.next().unwrap_or_default(),
                    other_files: paths.collect(),
                    total_bytes: if landed_bytes > 0 {
                        landed_bytes
                    } else {
                        report
                            .bytes_from_webseeds
                            .saturating_add(report.bytes_from_peers)
                    },
                    hash_hex: String::new(),
                })
            })
        })
    }

    /// Asks the peers behind a magnet link for the name, the files and the hashes.
    pub async fn torrent_details(
        &self,
        id: &str,
        desc: &ResumeDescriptor,
        link: &[u8],
        access: &JobAccess,
    ) -> Result<TorrentDetails, ProtocolFailure> {
        let damaged = |what: &dyn std::fmt::Display| {
            ProtocolFailure::new(ErrorCode::InternalError, format!("cannot resume: {what}"))
        };
        let link = std::str::from_utf8(link).map_err(|e| damaged(&e))?;
        let magnet = parse_magnet_uri(link).map_err(|e| damaged(&e))?;
        let mut cfg = self.torrent_config(desc, &TorrentRun::default());
        let snapshot = self.register_peer_snapshot(id);
        let seen = snapshot.subscribe();
        cfg.snapshot = Some(snapshot);
        let transport = self.transport.paced_by(Arc::clone(&access.pacer));
        let engine = TorrentEngine::new(transport);
        let work = engine.fetch_metadata(&magnet, &cfg, access.cancel.clone());
        followed(work, seen, access)
            .await
            .map_err(|e| torrent_failure(&e))
    }
}

/// Files get their names only when all of them are complete, and none replaces one that is there.
/// That is said before gigabytes are loaded.
fn refuse_existing(
    meta: &TorrentMetadata,
    dest_dir: &Path,
    selected: Option<&[usize]>,
) -> Result<(), ProtocolFailure> {
    // The transfer itself says what is wrong with the folder or the choice.
    let Ok(layout) = build_layout(meta, dest_dir, selected) else {
        return Ok(());
    };
    let mut selected = layout.files.iter().filter(|file| file.selected);
    match selected.find(|file| file.final_path.exists()) {
        Some(file) => Err(ProtocolFailure::new(
            ErrorCode::Conflict,
            format!("`{}` is in this folder already", file.relative_path),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_magnet_link_names_the_row() {
        let link = format!("MAGNET:?xt=urn:btih:{HASH}&dn=A%2FB%3A%20disc");
        let torrent = NewTorrent::read(&link).unwrap();
        assert!(torrent.meta.is_none());
        assert!(!torrent.name.contains(['/', ':']), "{}", torrent.name);
        assert_eq!(torrent.origin, format!("{TORRENT_ORIGIN}{HASH}"));

        let bare = NewTorrent::read(&format!("magnet:?xt=urn:btih:{HASH}")).unwrap();
        assert_eq!(bare.name, "Torrent 01234567");
        let v2 = format!("magnet:?xt=urn:btmh:1220{HASH}{}", &HASH[..24]);
        let refused = NewTorrent::read(&v2).err().unwrap();
        assert!(refused.envelope.error.message.contains("v2"));
        assert!(NewTorrent::read("magnet:?dn=nothing").is_err());
    }

    #[test]
    fn a_row_is_told_about_a_new_phase_at_once_and_about_numbers_rarely() {
        let mut news = News::default();
        let mut now = PeerSnapshot::default();
        assert!(!news.is_new(&now));
        now.phase = TorrentPhase::Downloading;
        assert!(news.is_new(&now));
        now.connected = 3;
        assert!(!news.is_new(&now), "too soon");
    }
}
