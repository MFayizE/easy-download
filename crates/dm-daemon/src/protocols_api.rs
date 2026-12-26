//! Phase 5 M5.4 daemon protocol handlers (`Metalink`, `BitTorrent`, `SFTP TOFU`,
//! `DoH`, `NIC binding`, fail-closed `VPN kill-switch`, and `SecretVault`-backed
//! unified scheme dispatch for `sftp://`, `ftps://`, `ftp://`, `s3://`, `hf://`, `gh://`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dm_core::traits::BoxFuture;
use dm_db::{NewDownloadRecord, SqliteStore};
use dm_ipc::ApiError;
use dm_net::{
    BandwidthPacer, CLOUDFLARE_BOOTSTRAP_IPS, CLOUDFLARE_DOH_ENDPOINT, DnsMode,
    QUAD9_BOOTSTRAP_IPS, QUAD9_DOH_ENDPOINT, SecureHttpTransport, validate_doh_config,
};
use dm_platform::{AppMode, NetworkBindingPolicy, NetworkInterface, list_network_interfaces};
use dm_postproc::vault::{SecretKind, SecretVault};
use dm_protocol::v1::{
    ChecksumAlgo, ChecksumSpec, DnsModeDto, DownloadState, EnqueueRequest, EnqueueResponse,
    MetalinkEnqueueRequest, NetworkInterfaceDto, NetworkSettingsDto, PriorityMode, SchemeOptions,
    SftpApproveHostKeyRequest, SftpApproveHostKeyResponse, TorrentEnqueueRequest,
};
use dm_protocol::{ErrorCode, Redacted};
use dm_protocols::cloud::ResolvedCloudTarget;
use dm_protocols::cloud::github::resolve_github_release_asset;
use dm_protocols::cloud::hf::resolve_hf_uri;
use dm_protocols::cloud::s3::{
    SigV4Credentials, build_s3_endpoint_url, build_signed_s3_headers, parse_s3_uri,
};
use dm_protocols::ftps::{
    FtpsDownloadConfig, FtpsError, download_ftps_with_resolver, parse_ftp_url,
};
use dm_protocols::hooks::{Hooks, Progress};
use dm_protocols::metalink::{
    MAX_METALINK_BYTES, MetalinkFile, MultiMirrorSwarm, SwarmConfig, SwarmError, parse_metalink,
};
use dm_protocols::sftp::{
    KnownHostsMode, KnownHostsStore, SftpAuth, SftpClient, SftpDownloadConfig, SftpError,
    parse_sftp_url,
};
use dm_protocols::torrent::{
    PeerSnapshot, TorrentDownloadConfig, TorrentEngine, TorrentEngineError, TorrentMetadata,
    TorrentNetworkPolicy, parse_magnet_uri, parse_torrent_bytes,
};
use http::StatusCode;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

use crate::resume::{self, ResumeDescriptor, ResumeKind};

pub const NETWORK_SETTINGS_DB_KEY: &str = "network_settings_v1";

/// Hard cap on the base64 `.torrent` payload accepted from any IPC/CLI client (checked before
/// any decode buffer is allocated).
pub const MAX_TORRENT_B64_BYTES: usize = 24 * 1024 * 1024;
/// Maximum `bind_interface` setting length (OS interface names and IP literals are far shorter).
pub const MAX_BIND_INTERFACE_BYTES: usize = 128;

/// Terminal result of a non-HTTP background transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSuccess {
    pub final_path: String,
    pub total_bytes: u64,
    pub hash_hex: String,
}

/// Failure of a non-HTTP background transfer, already mapped onto the stable error enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolFailure {
    pub code: ErrorCode,
    pub message: String,
}

pub type ProtocolOutcome = Result<ProtocolSuccess, ProtocolFailure>;

/// What the daemon gives a transfer: its end from outside, its speed limit and its progress.
pub struct JobAccess {
    pub cancel: CancellationToken,
    pub pacer: Arc<BandwidthPacer>,
    pub progress: Progress,
}

impl JobAccess {
    fn hooks(&self) -> Hooks {
        Hooks {
            pacer: Some(Arc::clone(&self.pacer)),
            progress: Some(Arc::clone(&self.progress)),
        }
    }
}

/// A fully-prepared non-HTTP transfer (Metalink, BitTorrent, direct `sftp://`/`ftps://`/`ftp://`).
///
/// The daemon owns the lifecycle: it runs in the slot of an ordinary download (so the waiting
/// line, pause, cancel, delete, kill-switch and shutdown reach it exactly like an HTTP one), and
/// the orchestrator persists the terminal state from the returned [`ProtocolOutcome`].
pub type ProtocolJob = Box<dyn FnOnce(JobAccess) -> BoxFuture<'static, ProtocolOutcome> + Send>;

/// Formats `t` as an AWS SigV4 `x-amz-date` value (`YYYYMMDDTHHMMSSZ`, UTC) without any
/// date/time crate. Times before the Unix epoch clamp to the epoch.
#[must_use]
pub fn format_amz_date_utc(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(i64::MAX / 2);
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 -> proleptic Gregorian `(y, m, d)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    // `doy`/`mp` are bounded above, so these conversions cannot fail.
    let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1); // [1, 31]
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1); // [1, 12]
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Validates the persisted/IPC `bind_interface` string (`<= 128` bytes, no control characters).
fn validate_bind_interface(raw: &str) -> Result<(), ApiError> {
    if raw.len() > MAX_BIND_INTERFACE_BYTES {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            format!("bind_interface must be at most {MAX_BIND_INTERFACE_BYTES} bytes"),
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "bind_interface must not contain control characters",
        ));
    }
    Ok(())
}

fn swarm_failure(e: &SwarmError) -> ProtocolFailure {
    let code = match e {
        SwarmError::Net(net) => net.to_error_code(),
        SwarmError::InvalidManifest(_) => ErrorCode::InvalidUrl,
        SwarmError::DestinationExists(_) => ErrorCode::Conflict,
        // Mirror dials refused by the fail-closed kill-switch surface inside the aggregate
        // "all mirrors exhausted" error; keep the precise code so the job is *paused*.
        _ if e.to_string().contains("VPN kill-switch") => ErrorCode::VpnKillSwitchTriggered,
        _ => ErrorCode::InternalError,
    };
    ProtocolFailure {
        code,
        message: e.to_string(),
    }
}

fn torrent_failure(e: &TorrentEngineError) -> ProtocolFailure {
    let code = match e {
        TorrentEngineError::KillSwitch(_) => ErrorCode::VpnKillSwitchTriggered,
        _ => ErrorCode::InternalError,
    };
    ProtocolFailure {
        code,
        message: e.to_string(),
    }
}

fn sftp_failure(e: &SftpError) -> ProtocolFailure {
    let code = match e {
        SftpError::KillSwitch(_) => ErrorCode::VpnKillSwitchTriggered,
        SftpError::SsrfBlocked(_) => ErrorCode::SsrfBlocked,
        SftpError::InvalidUrl(_) => ErrorCode::InvalidUrl,
        SftpError::AuthFailed => ErrorCode::Unauthorized,
        SftpError::UnknownHostKey { .. }
        | SftpError::HostKeyMismatch { .. }
        | SftpError::DestinationExists(_) => ErrorCode::Conflict,
        _ => ErrorCode::InternalError,
    };
    ProtocolFailure {
        code,
        message: e.to_string(),
    }
}

fn ftps_failure(e: &FtpsError) -> ProtocolFailure {
    let code = match e {
        FtpsError::KillSwitch(_) => ErrorCode::VpnKillSwitchTriggered,
        FtpsError::SsrfBlocked(_) => ErrorCode::SsrfBlocked,
        FtpsError::InvalidUrl(_) | FtpsError::UnsafeInput { .. } => ErrorCode::InvalidUrl,
        FtpsError::TlsRequired(_) | FtpsError::DestinationExists(_) => ErrorCode::Conflict,
        _ => ErrorCode::InternalError,
    };
    ProtocolFailure {
        code,
        message: e.to_string(),
    }
}

/// Daemon-owned Phase 5 protocol, DoH, NIC binding, and SFTP `known_hosts` state.
pub struct DaemonProtocols {
    transport: Arc<SecureHttpTransport>,
    known_hosts: Arc<KnownHostsStore>,
    settings: RwLock<NetworkSettingsDto>,
    default_dest_dir: PathBuf,
    /// `<data>/resume`: owner-only Metalink / `.torrent` payload files backing resume descriptors.
    resume_dir: PathBuf,
    /// Live swarm view of each torrent job (`GET /v1/downloads/{id}/peers`).
    peer_snapshots: Mutex<HashMap<String, watch::Receiver<PeerSnapshot>>>,
}

impl DaemonProtocols {
    pub async fn new(
        store: &SqliteStore,
        transport: Arc<SecureHttpTransport>,
        config_dir: &Path,
        default_dest_dir: PathBuf,
        portable: bool,
        resume_dir: PathBuf,
    ) -> Self {
        let mode = if portable {
            AppMode::Portable(config_dir.to_path_buf())
        } else {
            AppMode::Standard
        };
        let known_hosts = Arc::new(KnownHostsStore::new(KnownHostsMode::from_app_mode(
            &mode, config_dir,
        )));
        let loaded = match store.get_setting(NETWORK_SETTINGS_DB_KEY).await {
            Ok(Some(json)) => serde_json::from_str::<NetworkSettingsDto>(&json).unwrap_or_default(),
            _ => NetworkSettingsDto::default(),
        };
        // Best-effort apply saved settings onto live transport on startup.
        if let Err(err) = apply_network_settings_to_transport(&transport, &loaded) {
            warn!(error = %err.envelope.error.message, "failed applying saved network settings on startup; keeping defaults");
        }
        Self {
            transport,
            known_hosts,
            settings: RwLock::new(loaded),
            default_dest_dir,
            resume_dir,
            peer_snapshots: Mutex::new(HashMap::new()),
        }
    }

    /// Directory holding the persisted Metalink / `.torrent` payloads.
    pub fn resume_dir(&self) -> &Path {
        &self.resume_dir
    }

    /// Persists the non-secret resume descriptor (and optional manifest payload) for `id`.
    pub async fn persist_resume(
        &self,
        store: &SqliteStore,
        id: &str,
        desc: ResumeDescriptor,
        payload: Option<&[u8]>,
    ) -> Result<(), ApiError> {
        resume::persist(store, &self.resume_dir, id, desc, payload)
            .await
            .map_err(|e| ApiError::internal(format!("failed persisting resume descriptor: {e}")))
    }

    /// Deletes the descriptor + payload files of `id` (Completed / Cancelled / deleted).
    pub async fn scrub_resume(&self, store: &SqliteStore, id: &str) {
        resume::scrub(store, &self.resume_dir, id).await;
        self.forget_peer_snapshot(id);
    }

    /// Creates (or replaces) the live peer-snapshot channel of torrent job `id`.
    pub fn register_peer_snapshot(&self, id: &str) -> watch::Sender<PeerSnapshot> {
        let (tx, rx) = watch::channel(PeerSnapshot::default());
        if let Ok(mut map) = self.peer_snapshots.lock() {
            map.insert(id.to_owned(), rx);
        }
        tx
    }

    /// Latest swarm view of torrent job `id` (`None` before the job ever started).
    #[must_use]
    pub fn peer_snapshot(&self, id: &str) -> Option<PeerSnapshot> {
        self.peer_snapshots
            .lock()
            .ok()
            .and_then(|map| map.get(id).map(|rx| rx.borrow().clone()))
    }

    /// Drops the swarm view of a terminal / deleted download.
    pub fn forget_peer_snapshot(&self, id: &str) {
        if let Ok(mut map) = self.peer_snapshots.lock() {
            map.remove(id);
        }
    }

    pub fn current_settings(&self) -> NetworkSettingsDto {
        self.settings
            .read()
            .map_or_else(|_| NetworkSettingsDto::default(), |g| g.clone())
    }

    pub fn current_binding(&self) -> NetworkBindingPolicy {
        self.transport.network_binding()
    }

    pub fn known_hosts(&self) -> &Arc<KnownHostsStore> {
        &self.known_hosts
    }

    pub async fn update_settings(
        &self,
        store: &SqliteStore,
        dto: NetworkSettingsDto,
    ) -> Result<NetworkSettingsDto, ApiError> {
        if let Some(raw) = dto.bind_interface.as_deref() {
            validate_bind_interface(raw.trim())?;
        }
        let clean = NetworkSettingsDto {
            dns_mode: dto.dns_mode,
            doh_endpoint: dto
                .doh_endpoint
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            doh_bootstrap_ips: dto
                .doh_bootstrap_ips
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
            bind_interface: dto
                .bind_interface
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            vpn_kill_switch: dto.vpn_kill_switch,
        };
        apply_network_settings_to_transport(&self.transport, &clean)?;

        let json = serde_json::to_string(&clean).map_err(|e| ApiError::internal(e.to_string()))?;
        store
            .set_setting(NETWORK_SETTINGS_DB_KEY, json)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Ok(mut g) = self.settings.write() {
            *g = clean.clone();
        }
        Ok(clean)
    }

    pub fn list_interfaces(&self) -> Result<Vec<NetworkInterfaceDto>, ApiError> {
        let ifaces = list_network_interfaces().map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(ifaces
            .into_iter()
            .map(|i| NetworkInterfaceDto {
                name: i.name,
                friendly_name: i.friendly_name,
                index: i.index,
                ipv6_index: i.ipv6_index,
                ips: i.ips.into_iter().map(|ip| ip.to_string()).collect(),
                is_up: i.is_up,
                is_loopback: i.is_loopback,
            })
            .collect())
    }

    pub fn approve_sftp_host_key(
        &self,
        req: &SftpApproveHostKeyRequest,
    ) -> Result<SftpApproveHostKeyResponse, ApiError> {
        if req.port == 0 {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "SSH port must be 1..=65535",
            ));
        }
        let fp = self
            .known_hosts
            .approve_host_key(&req.host, req.port, &req.key_openssh)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    ApiError::conflict(ErrorCode::Conflict, e.to_string())
                } else {
                    ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string())
                }
            })?;
        Ok(SftpApproveHostKeyResponse {
            host: req.host.trim().to_owned(),
            port: req.port,
            sha256_fingerprint: fp,
        })
    }

    /// Validates and records a Metalink download, returning the not-yet-running job for the
    /// orchestrator to register in its task registry (`fetch_cancel` only bounds the optional
    /// manifest fetch; the job receives its own token when registered).
    #[allow(clippy::too_many_lines)]
    pub async fn enqueue_metalink(
        &self,
        store: &Arc<SqliteStore>,
        req: MetalinkEnqueueRequest,
        fetch_cancel: CancellationToken,
    ) -> Result<EnqueueResponse, ApiError> {
        // Bound the payload BEFORE trimming/copying it anywhere.
        if req.xml_or_url.len() > MAX_METALINK_BYTES {
            return Err(ApiError::bad_request(
                ErrorCode::PayloadTooLarge,
                format!("xml_or_url exceeds the {MAX_METALINK_BYTES}-byte Metalink limit"),
            ));
        }
        let input = req.xml_or_url.trim();
        if input.is_empty() {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "xml_or_url must not be empty",
            ));
        }
        let is_link = input.starts_with("http://") || input.starts_with("https://");
        let xml_bytes = if is_link && input.contains('\n') {
            mirror_document(input)?.into_bytes()
        } else if is_link {
            let resp = self
                .transport
                .get_bounded(
                    input,
                    BTreeMap::new(),
                    None,
                    None,
                    req.allow_private_network,
                    None,
                    MAX_METALINK_BYTES,
                    fetch_cancel,
                )
                .await
                .map_err(|e| map_net_err(&e))?;
            if !(200..300).contains(&resp.status) {
                return Err(ApiError::bad_request(
                    ErrorCode::InvalidUrl,
                    format!("Metalink fetch returned HTTP {}", resp.status),
                ));
            }
            resp.body
        } else {
            input.as_bytes().to_vec()
        };
        let doc = parse_metalink(&xml_bytes)
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
        let first_file = doc.files.first().ok_or_else(|| {
            ApiError::bad_request(ErrorCode::InvalidUrl, "Metalink contains no files")
        })?;
        let dest_dir = req
            .dest_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| self.default_dest_dir.clone(), PathBuf::from);
        let id = Uuid::now_v7().to_string();
        let mut desc = ResumeDescriptor::new(ResumeKind::Metalink, &dest_dir);
        desc.allow_private_network = req.allow_private_network;
        self.persist_resume(store, &id, desc, Some(&xml_bytes))
            .await?;
        // Of several mirrors the first one stands for all.
        let origin_label = if is_link {
            input.lines().next().unwrap_or(input).trim().to_owned()
        } else {
            format!("metalink://{}", first_file.name)
        };
        // Known only when every file declares a size.
        let declared_total = doc
            .files
            .iter()
            .try_fold(0u64, |acc, f| f.size.map(|s| acc.saturating_add(s)));
        if let Err(e) = store
            .insert_download(NewDownloadRecord {
                id: Some(id.clone()),
                state: DownloadState::Queued,
                scheme: "metalink".to_owned(),
                original_url: origin_label,
                referrer_url: None,
                source_title: Some(first_file.name.clone()),
                filename: first_file.name.clone(),
                dest_dir: dest_dir.to_string_lossy().into_owned(),
                final_path: None,
                temp_path: None,
                total_bytes: declared_total,
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                category: "metalink".to_owned(),
                tags: vec!["metalink".to_owned()],
                notes: String::new(),
            })
            .await
        {
            self.scrub_resume(store, &id).await;
            return Err(ApiError::internal(e.to_string()));
        }

        Ok(EnqueueResponse {
            id,
            state: DownloadState::Queued,
            dedup_warning: None,
        })
    }

    #[allow(clippy::too_many_lines)]
    pub async fn enqueue_torrent(
        &self,
        store: &Arc<SqliteStore>,
        req: TorrentEnqueueRequest,
        is_watched: impl Fn(&Path) -> bool + Send,
    ) -> Result<EnqueueResponse, ApiError> {
        if !req.seed_ratio.is_finite() || req.seed_ratio < 0.0 {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "seed_ratio must be a finite number >= 0",
            ));
        }
        // Bound the payload BEFORE any decode buffer is allocated.
        if req.magnet_or_torrent_b64.len() > MAX_TORRENT_B64_BYTES {
            return Err(ApiError::bad_request(
                ErrorCode::PayloadTooLarge,
                format!("torrent payload exceeds {MAX_TORRENT_B64_BYTES} bytes"),
            ));
        }
        let input = req.magnet_or_torrent_b64.trim();
        let (meta, raw_torrent) = if input.starts_with("magnet:") {
            let magnet = parse_magnet_uri(input)
                .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            let hash_label = magnet
                .info_hash_v1
                .as_ref()
                .map_or_else(|| "v2".to_owned(), hex_prefix);
            return Err(ApiError::bad_request(
                ErrorCode::Conflict,
                format!(
                    "magnet parsed (info_hash={hash_label}..); metadata fetch requires BEP-9 peer discovery (upload .torrent file directly in M5.4)"
                ),
            ));
        } else {
            let raw = decode_base64_std(input).ok_or_else(|| {
                ApiError::bad_request(ErrorCode::InvalidUrl, "invalid base64 .torrent payload")
            })?;
            let parsed = parse_torrent_bytes(&raw)
                .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            (parsed, raw)
        };
        let dest_dir = req
            .dest_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| self.default_dest_dir.clone(), PathBuf::from);
        // The torrent names folders of its own, which can lead into the watch folder.
        let folders: BTreeSet<&[String]> = meta
            .files
            .iter()
            .filter_map(|file| file.segments.split_last().map(|(_, folders)| folders))
            .collect();
        if folders
            .iter()
            .any(|inner| is_watched(&dest_dir.join(inner.iter().collect::<PathBuf>())))
        {
            return Err(ApiError::bad_request(
                ErrorCode::Conflict,
                "the watch folder must not be a folder for downloads",
            ));
        }
        let id = Uuid::now_v7().to_string();
        let display_name = meta.name.clone();
        let mut desc = ResumeDescriptor::new(ResumeKind::Torrent, &dest_dir);
        desc.allow_private_network = req.allow_private_network;
        desc.allow_lan_peers = req.allow_lan_peers;
        desc.selected_files.clone_from(&req.selected_files);
        desc.seed_ratio = req.seed_ratio;
        self.persist_resume(store, &id, desc, Some(&raw_torrent))
            .await?;

        if let Err(e) = store
            .insert_download(NewDownloadRecord {
                id: Some(id.clone()),
                state: DownloadState::Queued,
                scheme: "torrent".to_owned(),
                original_url: meta.sanitized_origin_uri(),
                referrer_url: None,
                source_title: Some(display_name.clone()),
                filename: display_name.clone(),
                dest_dir: dest_dir.to_string_lossy().into_owned(),
                final_path: None,
                temp_path: None,
                total_bytes: Some(meta.total_length),
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                category: "torrent".to_owned(),
                tags: vec!["torrent".to_owned()],
                notes: String::new(),
            })
            .await
        {
            self.scrub_resume(store, &id).await;
            return Err(ApiError::internal(e.to_string()));
        }

        Ok(EnqueueResponse {
            id,
            state: DownloadState::Queued,
            dedup_warning: None,
        })
    }

    /// Builds the Metalink job. `resume` re-verifies an existing `.ddpart` piece by piece (and
    /// accepts an already-landed, fully verified file) instead of starting over.
    fn metalink_job(
        &self,
        files: Vec<MetalinkFile>,
        dest_dir: PathBuf,
        allow_private_network: bool,
        resume: bool,
    ) -> ProtocolJob {
        let transport = Arc::clone(&self.transport);
        Box::new(move |access| {
            Box::pin(async move {
                let transport = transport.paced_by(Arc::clone(&access.pacer));
                let all_sizes = files.iter().try_fold(0u64, |sum, f| Some(sum + f.size?));
                // Multi-file Metalinks are ONE download: aggregate every file, report once.
                let mut first_path: Option<String> = None;
                let mut first_hash = String::new();
                let mut total_bytes = 0u64;
                let file_count = files.len();
                for file in &files {
                    let (progress, before) = (Arc::clone(&access.progress), total_bytes);
                    let hooks = Hooks {
                        pacer: None,
                        progress: Some(Arc::new(move |done, _| {
                            progress(before.saturating_add(done), all_sizes);
                        })),
                    };
                    let config = SwarmConfig {
                        allow_private_network,
                        resume,
                        // Paused / kill-switched / crashed transfers keep their `.ddpart` for resume.
                        keep_partial: true,
                        hooks,
                        ..SwarmConfig::default()
                    };
                    let report = MultiMirrorSwarm::new(transport.clone(), config)
                        .download(file, &dest_dir, access.cancel.clone())
                        .await
                        .map_err(|e| swarm_failure(&e))?;
                    total_bytes = total_bytes.saturating_add(report.total_bytes);
                    if first_path.is_none() {
                        first_path = Some(report.final_path.to_string_lossy().into_owned());
                        first_hash = report
                            .verified_full_hash
                            .as_ref()
                            .map(|h| h.hex.clone())
                            .unwrap_or_default();
                    }
                }
                Ok(ProtocolSuccess {
                    final_path: first_path.unwrap_or_default(),
                    total_bytes,
                    // A single full-file digest only describes a single-file Metalink.
                    hash_hex: if file_count == 1 {
                        first_hash
                    } else {
                        String::new()
                    },
                })
            })
        })
    }

    /// Torrent engine configuration from the *current* network settings (so a resume after a
    /// kill-switch trip honours the live bind interface / kill-switch state).
    fn torrent_config(
        &self,
        selected_files: Option<Vec<usize>>,
        seed_ratio: f64,
        allow_private_network: bool,
        allow_lan_peers: bool,
        resume: bool,
    ) -> TorrentDownloadConfig {
        let net_settings = self.current_settings();
        TorrentDownloadConfig {
            selected_files,
            seed_ratio,
            network: TorrentNetworkPolicy {
                bind_interface: net_settings.bind_interface,
                vpn_kill_switch: net_settings.vpn_kill_switch,
                allow_private_network,
                allow_lan_peers,
                ..TorrentNetworkPolicy::default()
            },
            resume,
            ..TorrentDownloadConfig::default()
        }
    }

    fn torrent_job(
        &self,
        id: &str,
        meta: TorrentMetadata,
        dest_dir: PathBuf,
        mut cfg: TorrentDownloadConfig,
    ) -> ProtocolJob {
        cfg.snapshot = Some(self.register_peer_snapshot(id));
        let transport = Arc::clone(&self.transport);
        Box::new(move |access| {
            Box::pin(async move {
                let engine = TorrentEngine::new(transport.paced_by(Arc::clone(&access.pacer)));
                let report = engine
                    .download(&meta, &dest_dir, cfg, access.cancel)
                    .await
                    .map_err(|e| torrent_failure(&e))?;
                // Landed sizes (not wire counters): a resumed transfer re-uses staged pieces.
                let landed_bytes = report
                    .landed_files
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok())
                    .fold(0u64, |acc, m| acc.saturating_add(m.len()));
                Ok(ProtocolSuccess {
                    final_path: report
                        .landed_files
                        .first()
                        .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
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

    /// Rebuilds the job of a paused / failed / crash-recovered non-HTTP download from its
    /// persisted descriptor. Credentials are read from `vault` only when the job runs.
    ///
    /// `restart_from_zero` discards staged `.ddpart` data first (SFTP / FTPS / FTP) or disables
    /// piece reuse (Metalink / BitTorrent).
    ///
    /// # Errors
    /// [`ProtocolFailure`] (`INTERNAL_ERROR`) when the descriptor / payload is unusable.
    pub fn job_from_descriptor(
        self: &Arc<Self>,
        id: &str,
        desc: &ResumeDescriptor,
        payload: Option<&[u8]>,
        origin_url: &str,
        vault: Arc<dyn SecretVault>,
        restart_from_zero: bool,
    ) -> Result<ProtocolJob, ProtocolFailure> {
        let bad = |what: &str| ProtocolFailure {
            code: ErrorCode::InternalError,
            message: format!("cannot resume: {what}"),
        };
        let dest_dir = PathBuf::from(&desc.dest_dir);
        match desc.kind {
            ResumeKind::Metalink => {
                let bytes = payload.ok_or_else(|| bad("Metalink payload missing"))?;
                let doc = parse_metalink(bytes).map_err(|e| bad(&e.to_string()))?;
                Ok(self.metalink_job(
                    doc.files,
                    dest_dir,
                    desc.allow_private_network,
                    !restart_from_zero,
                ))
            }
            ResumeKind::Torrent => {
                let bytes = payload.ok_or_else(|| bad("torrent payload missing"))?;
                let meta = parse_torrent_bytes(bytes).map_err(|e| bad(&e.to_string()))?;
                let cfg = self.torrent_config(
                    desc.selected_files.clone(),
                    desc.seed_ratio,
                    desc.allow_private_network,
                    desc.allow_lan_peers,
                    !restart_from_zero,
                );
                Ok(self.torrent_job(id, meta, dest_dir, cfg))
            }
            ResumeKind::Sftp | ResumeKind::Ftps | ResumeKind::Ftp => {
                // `username` is stored exactly as it appeared in the (percent-encoded) URL
                // userinfo, so it is re-inserted verbatim after the scheme separator.
                let raw_url = match desc.username.as_deref().filter(|u| !u.is_empty()) {
                    Some(user) => {
                        if user
                            .chars()
                            .any(|c| matches!(c, '@' | '/' | ':' | '?' | '#') || c.is_control())
                        {
                            return Err(bad("stored username is malformed"));
                        }
                        let (scheme, rest) = origin_url
                            .split_once("://")
                            .ok_or_else(|| bad("stored URL invalid"))?;
                        format!("{scheme}://{user}@{rest}")
                    }
                    None => origin_url.to_owned(),
                };
                let direct = validate_direct_transfer_url(&raw_url)
                    .map_err(|e| bad(&e.envelope.error.message))?;
                if restart_from_zero {
                    let mut part = dest_dir.join(&direct.filename).into_os_string();
                    part.push(".");
                    part.push(dm_protocol::PARTIAL_FILE_EXTENSION);
                    let _ = std::fs::remove_file(PathBuf::from(part));
                }
                Ok(self.direct_transfer_job(
                    raw_url,
                    dest_dir,
                    vault,
                    desc.allow_private_network,
                    desc.allow_plaintext_ftp,
                ))
            }
        }
    }

    /// Resolves `s3://`, `hf://`, or `gh://` into a signed/unauthenticated HTTPS URL + headers
    /// using credentials pulled strictly from `SecretVault` (zero plaintext secrets in SQLite).
    ///
    /// The returned [`ResolvedCloudTarget::expected_sha256`] (Hugging Face `X-Linked-Etag`, GitHub
    /// asset `digest`) lets the caller arm automatic SHA-256 verification.
    pub async fn resolve_cloud_uri(
        &self,
        raw_url: &str,
        vault: &dyn SecretVault,
        allow_private_network: bool,
        options: &SchemeOptions,
        cancel: CancellationToken,
    ) -> Result<ResolvedCloudTarget, ApiError> {
        if raw_url.starts_with("hf://") {
            let tok = vault.get(&SecretKind::HfToken).ok().flatten();
            return resolve_hf_uri(
                &self.transport,
                raw_url,
                None,
                tok.as_ref(),
                allow_private_network,
                None,
                cancel,
            )
            .await
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()));
        }
        if raw_url.starts_with("gh://") {
            let tok = vault.get(&SecretKind::GithubToken).ok().flatten();
            return resolve_github_release_asset(
                &self.transport,
                raw_url,
                None,
                tok.as_ref(),
                allow_private_network,
                None,
                cancel,
            )
            .await
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()));
        }
        if raw_url.starts_with("s3://") {
            let ak = vault
                .get(&SecretKind::S3AccessKey)
                .ok()
                .flatten()
                .ok_or_else(|| {
                    ApiError::bad_request(
                        ErrorCode::Unauthorized,
                        "S3 access key not configured in vault (`s3_access_key`)",
                    )
                })?;
            let sk = vault
                .get(&SecretKind::S3SecretKey)
                .ok()
                .flatten()
                .ok_or_else(|| {
                    ApiError::bad_request(
                        ErrorCode::Unauthorized,
                        "S3 secret key not configured in vault (`s3_secret_key`)",
                    )
                })?;
            let now = SystemTime::now();
            return resolve_s3_target(raw_url, ak, sk, options, allow_private_network, now);
        }
        Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "unsupported cloud scheme",
        ))
    }

    /// Builds the [`ProtocolJob`] for a direct `sftp://`, `ftps://`, or `ftp://` transfer. The
    /// URL must already have passed [`validate_direct_transfer_url`]; credentials come from the
    /// vault at run time and never touch SQLite.
    fn direct_transfer_job(
        self: &Arc<Self>,
        raw_url: String,
        dest_dir: PathBuf,
        vault: Arc<dyn SecretVault>,
        allow_private_network: bool,
        allow_plaintext_ftp: bool,
    ) -> ProtocolJob {
        let this = Arc::clone(self);
        Box::new(move |access| {
            Box::pin(async move {
                let (final_path, total_bytes) = this
                    .run_direct_sftp_or_ftps(
                        &raw_url,
                        &dest_dir,
                        vault.as_ref(),
                        allow_private_network,
                        allow_plaintext_ftp,
                        access,
                    )
                    .await?;
                Ok(ProtocolSuccess {
                    final_path: final_path.to_string_lossy().into_owned(),
                    total_bytes,
                    hash_hex: String::new(),
                })
            })
        })
    }

    /// Runs a direct `sftp://`, `ftps://`, or `ftp://` transfer pulling credentials from `SecretVault`.
    async fn run_direct_sftp_or_ftps(
        &self,
        raw_url: &str,
        dest_dir: &Path,
        vault: &dyn SecretVault,
        allow_private_network: bool,
        allow_plaintext_ftp: bool,
        access: JobAccess,
    ) -> Result<(PathBuf, u64), ProtocolFailure> {
        let hooks = access.hooks();
        let cancel = access.cancel;
        let binding = self.current_binding();
        if raw_url.starts_with("sftp://") {
            let username = url::Url::parse(raw_url)
                .ok()
                .filter(|u| !u.username().is_empty())
                .map_or_else(|| "anonymous".to_owned(), |u| u.username().to_owned());
            let auth = if let Ok(Some(pk)) = vault.get(&SecretKind::SshPrivateKey) {
                let passphrase = vault.get(&SecretKind::SshPassphrase).ok().flatten();
                SftpAuth::PrivateKey {
                    username,
                    private_key_openssh: pk,
                    passphrase,
                }
            } else if let Ok(Some(pw)) = vault.get(&SecretKind::SftpPassword) {
                SftpAuth::Password {
                    username,
                    password: pw,
                }
            } else {
                return Err(ProtocolFailure {
                    code: ErrorCode::Unauthorized,
                    message:
                        "configure `ssh_private_key` or `sftp_password` in vault before SFTP downloads"
                            .to_owned(),
                });
            };
            let client =
                SftpClient::with_resolver((*self.known_hosts).clone(), self.transport.resolver());
            let report = client
                .download(
                    raw_url,
                    dest_dir,
                    SftpDownloadConfig {
                        auth,
                        allow_private_network,
                        resume: true,
                        overwrite_existing: false,
                        connect_timeout: Duration::from_secs(10),
                        origin_timestamp_secs: 0,
                        network_binding: binding,
                        hooks,
                    },
                    cancel,
                )
                .await
                .map_err(|e| sftp_failure(&e))?;
            return Ok((report.final_path, report.total_bytes));
        }

        let pw = vault
            .get(&SecretKind::FtpPassword)
            .ok()
            .flatten()
            .unwrap_or_else(|| Redacted::new("anonymous@example.com".to_owned()));
        let report = download_ftps_with_resolver(
            raw_url,
            dest_dir,
            FtpsDownloadConfig {
                password: pw,
                allow_private_network,
                allow_plaintext_ftp,
                network_binding: binding,
                hooks,
                ..FtpsDownloadConfig::default()
            },
            self.transport.resolver(),
            cancel,
        )
        .await
        .map_err(|e| ftps_failure(&e))?;
        Ok((report.final_path, report.total_bytes))
    }
}

/// Folds a resolved cloud target into the enqueue request: HTTPS URL, origin-scoped headers
/// (caller headers win), file-name hint, and — unless the caller supplied their own checksum —
/// the provider-published SHA-256 (Hugging Face `X-Linked-Etag`, GitHub asset `digest`) so
/// `dm-core` verifies the finished file automatically.
pub fn apply_resolved_cloud_target(req: &mut EnqueueRequest, resolved: ResolvedCloudTarget) {
    req.url = resolved.download_url;
    for (k, v) in resolved.headers {
        req.headers.entry(k).or_insert(v);
    }
    if req.filename.is_none() {
        req.filename = resolved.filename_hint;
    }
    if req.expected_checksum.is_none()
        && let Some(hex) = resolved.expected_sha256
    {
        req.expected_checksum = Some(ChecksumSpec {
            algo: ChecksumAlgo::Sha256,
            hex,
        });
    }
}

/// Builds the SigV4-signed S3 request for `raw_url` using the supplied wall-clock `now`.
fn resolve_s3_target(
    raw_url: &str,
    access_key: Redacted<String>,
    secret_key: Redacted<String>,
    options: &SchemeOptions,
    allow_private_network: bool,
    now: SystemTime,
) -> Result<ResolvedCloudTarget, ApiError> {
    let parsed = parse_s3_uri(raw_url)
        .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
    let region = options.s3_region.as_deref().unwrap_or("us-east-1").trim();
    // It becomes part of the server name.
    if region.is_empty()
        || !region
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "the S3 region may only have letters, digits and `-`",
        ));
    }
    let endpoint = options.s3_endpoint.as_deref();
    let url = build_s3_endpoint_url(&parsed, endpoint, region, allow_private_network)
        .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
    let creds = SigV4Credentials {
        access_key_id: access_key,
        secret_access_key: secret_key,
        session_token: None,
        region: region.to_owned(),
        service: "s3".to_owned(),
    };
    let headers = build_signed_s3_headers(&url, &creds, &format_amz_date_utc(now));
    Ok(ResolvedCloudTarget {
        download_url: url.into(),
        headers,
        expected_sha256: None,
        xet_hash: None,
        expected_size: None,
        filename_hint: parsed.key.rsplit('/').next().map(str::to_owned),
    })
}

/// Credential-free description of a validated direct `sftp://` / `ftps://` / `ftp://` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedDirectUrl {
    /// `sftp`, `ftps`, or `ftp`.
    pub scheme: &'static str,
    /// Origin URI safe to persist (no username, password, or query).
    pub sanitized_origin: String,
    /// Validated, traversal-free remote file name.
    pub filename: String,
    /// Non-secret login name embedded in the URL (never a password).
    pub username: Option<String>,
}

/// Synchronously validates a direct transfer URL **before** anything is written to SQLite:
/// rejects control characters, embedded passwords, empty/directory paths and unsafe file names.
pub fn validate_direct_transfer_url(raw_url: &str) -> Result<ValidatedDirectUrl, ApiError> {
    if raw_url.starts_with("sftp://") {
        let parsed = parse_sftp_url(raw_url)
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
        return Ok(ValidatedDirectUrl {
            scheme: "sftp",
            sanitized_origin: parsed.sanitized_origin_uri(),
            filename: parsed.filename,
            username: parsed.username,
        });
    }
    if raw_url.starts_with("ftps://") || raw_url.starts_with("ftp://") {
        let parsed = parse_ftp_url(raw_url)
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
        return Ok(ValidatedDirectUrl {
            scheme: if parsed.implicit_tls { "ftps" } else { "ftp" },
            sanitized_origin: parsed.sanitized_origin_uri(),
            filename: parsed.filename,
            username: parsed.username,
        });
    }
    Err(ApiError::bad_request(
        ErrorCode::InvalidUrl,
        "unsupported direct-transfer scheme",
    ))
}

/// Applies `NetworkSettingsDto` atomically onto `SecureHttpTransport` (`DoH` + `NIC` + kill-switch).
pub fn apply_network_settings_to_transport(
    transport: &SecureHttpTransport,
    dto: &NetworkSettingsDto,
) -> Result<(), ApiError> {
    let dns_mode = match dto.dns_mode {
        DnsModeDto::System => DnsMode::System,
        DnsModeDto::Cloudflare => DnsMode::Doh {
            endpoint: CLOUDFLARE_DOH_ENDPOINT.to_owned(),
            bootstrap_ips: CLOUDFLARE_BOOTSTRAP_IPS.to_vec(),
        },
        DnsModeDto::Quad9 => DnsMode::Doh {
            endpoint: QUAD9_DOH_ENDPOINT.to_owned(),
            bootstrap_ips: QUAD9_BOOTSTRAP_IPS.to_vec(),
        },
        DnsModeDto::Custom => {
            let endpoint = dto.doh_endpoint.as_deref().ok_or_else(|| {
                ApiError::bad_request(
                    ErrorCode::InvalidUrl,
                    "custom DoH mode requires an https:// doh_endpoint",
                )
            })?;
            let mut ips = Vec::with_capacity(dto.doh_bootstrap_ips.len());
            for raw_ip in &dto.doh_bootstrap_ips {
                let parsed = raw_ip.parse::<IpAddr>().map_err(|_| {
                    ApiError::bad_request(
                        ErrorCode::InvalidUrl,
                        format!("invalid DoH bootstrap IP `{raw_ip}`"),
                    )
                })?;
                ips.push(parsed);
            }
            let _ = validate_doh_config(endpoint, &ips)
                .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            DnsMode::Doh {
                endpoint: endpoint.to_owned(),
                bootstrap_ips: ips,
            }
        }
    };
    transport
        .set_dns_mode(dns_mode)
        .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;

    let bind_interface = dto
        .bind_interface
        .as_deref()
        .and_then(NetworkInterface::from_setting);
    transport.set_network_binding(NetworkBindingPolicy {
        bind_interface,
        vpn_kill_switch: dto.vpn_kill_switch,
    });
    Ok(())
}

/// Spawns the `1 s` background VPN kill-switch watcher (`T28`).
pub fn spawn_vpn_kill_switch_watcher(
    transport: Arc<SecureHttpTransport>,
    shutdown: CancellationToken,
    on_trip: Arc<dyn Fn(String) + Send + Sync + 'static>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tripped = false;
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                _ = interval.tick() => {
                    let policy = transport.network_binding();
                    if policy.vpn_kill_switch && policy.bind_interface.is_some() {
                        // `check_kill_switch` enumerates OS adapters synchronously
                        // (`GetAdaptersAddresses` / `getifaddrs`): keep it off the async workers.
                        let verdict = tokio::task::spawn_blocking(move || policy.check_kill_switch()).await;
                        match verdict {
                            Ok(Err(err)) => {
                                if !tripped {
                                    tripped = true;
                                    warn!(error = %err, "VPN kill-switch triggered; pausing active downloads");
                                    on_trip(err.to_string());
                                }
                            }
                            Ok(Ok(())) => {
                                if tripped {
                                    tripped = false;
                                    info!("bound VPN interface recovered");
                                }
                            }
                            Err(join_err) => {
                                warn!(error = %join_err, "kill-switch interface check did not complete");
                            }
                        }
                    } else {
                        tripped = false;
                    }
                }
            }
        }
    })
}

fn map_net_err(e: &dm_core::error::NetError) -> ApiError {
    let code = e.to_error_code();
    let status = match code {
        ErrorCode::VpnKillSwitchTriggered => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::SsrfBlocked | ErrorCode::InvalidUrl => StatusCode::BAD_REQUEST,
        _ => StatusCode::BAD_GATEWAY,
    };
    ApiError::new(status, code, e.to_string(), e.is_retryable())
}

fn hex_prefix(bytes: &[u8; 20]) -> String {
    let mut s = String::with_capacity(8);
    for b in &bytes[..4] {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// A metalink document for addresses of the same file, one in each line.
fn mirror_document(lines: &str) -> Result<String, ApiError> {
    let escaped = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let lines: Vec<String> = lines.lines().map(str::to_owned).collect();
    let mirrors = dm_core::dedup_mirrors(&lines);
    let first = mirrors
        .first()
        .and_then(|url| url::Url::parse(url).ok())
        .ok_or_else(|| ApiError::bad_request(ErrorCode::InvalidUrl, "no usable address"))?;
    let last = first
        .path_segments()
        .and_then(|mut parts| parts.next_back());
    let last = last.unwrap_or_default();
    let name = dm_net::headers::percent_decode_utf8(last).unwrap_or_else(|| last.to_owned());
    let name = dm_core::sanitize_filename(&name);
    let mut document = format!(
        "<metalink xmlns=\"urn:ietf:params:xml:ns:metalink\"><file name=\"{}\">",
        escaped(&name)
    );
    for (place, mirror) in (1..).zip(&mirrors) {
        let mirror = escaped(mirror);
        document.extend([
            "<url priority=\"",
            &place.to_string(),
            "\">",
            &mirror,
            "</url>",
        ]);
    }
    document += "</file></metalink>";
    Ok(document)
}

/// Strict standard-alphabet base64 decoder: whitespace is ignored, `=` padding is accepted only
/// in the final quantum, and the (already length-capped) input is never over-allocated.
fn decode_base64_std(input: &str) -> Option<Vec<u8>> {
    if input.len() > MAX_TORRENT_B64_BYTES {
        return None;
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let quanta = clean.as_chunks::<4>().0;
    let last = quanta.len().checked_sub(1)?;
    let mut out = Vec::with_capacity(quanta.len() * 3);
    for (i, chunk) in quanta.iter().enumerate() {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = if chunk[2] == b'=' {
            None
        } else {
            Some(val(chunk[2])?)
        };
        let d = if chunk[3] == b'=' {
            None
        } else {
            Some(val(chunk[3])?)
        };
        if c.is_none() && d.is_some() {
            return None;
        }
        // `=` may only appear in the final quantum (no mid-stream padding).
        if (c.is_none() || d.is_none()) && i != last {
            return None;
        }
        out.push((a << 2) | (b >> 4));
        if let Some(cv) = c {
            out.push((b << 4) | (cv >> 2));
            if let Some(dv) = d {
                out.push((cv << 6) | dv);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn amz_date_epoch_leap_days_century_and_known_instant() {
        assert_eq!(format_amz_date_utc(at(0)), "19700101T000000Z");
        assert_eq!(format_amz_date_utc(at(951_782_400)), "20000229T000000Z");
        assert_eq!(format_amz_date_utc(at(1_709_164_800)), "20240229T000000Z");
        // 2100 is NOT a leap year: the day after Feb 28 is Mar 1.
        assert_eq!(format_amz_date_utc(at(4_107_456_000)), "21000228T000000Z");
        assert_eq!(format_amz_date_utc(at(4_107_542_400)), "21000301T000000Z");
        assert_eq!(format_amz_date_utc(at(1_797_824_709)), "20261221T034509Z");
        // Last second of a day / year.
        assert_eq!(format_amz_date_utc(at(86_399)), "19700101T235959Z");
        assert_eq!(format_amz_date_utc(at(1_735_689_599)), "20241231T235959Z");
        // Pre-epoch clamps instead of panicking.
        assert_eq!(
            format_amz_date_utc(UNIX_EPOCH - Duration::from_secs(5)),
            "19700101T000000Z"
        );
    }

    #[test]
    fn amz_date_is_monotonic_and_well_formed_for_now() {
        let s = format_amz_date_utc(SystemTime::now());
        assert_eq!(s.len(), 16);
        assert!(s.ends_with('Z') && s.as_bytes()[8] == b'T');
        assert!(s[..8].bytes().all(|b| b.is_ascii_digit()));
        assert!(
            s.as_str() > "20260101T000000Z",
            "clock must be real, got {s}"
        );
    }

    #[test]
    fn s3_signing_uses_the_supplied_wall_clock_not_a_constant() {
        let now = at(1_797_824_709);
        let t = resolve_s3_target(
            "s3://bucket/dir/file.bin",
            Redacted::new("AKIDEXAMPLE".to_owned()),
            Redacted::new("secret".to_owned()),
            &SchemeOptions::default(),
            false,
            now,
        )
        .expect("resolve");
        let date = t
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-amz-date"))
            .map(|(_, v)| v.expose_secret().clone())
            .expect("x-amz-date header");
        assert_eq!(date, "20261221T034509Z");
        let later = resolve_s3_target(
            "s3://bucket/dir/file.bin",
            Redacted::new("AKIDEXAMPLE".to_owned()),
            Redacted::new("secret".to_owned()),
            &SchemeOptions::default(),
            false,
            at(1_797_824_710),
        )
        .expect("resolve later");
        let auth_a = t
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let auth_b = later
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        assert_ne!(
            auth_a.map(|(_, v)| v.expose_secret().clone()),
            auth_b.map(|(_, v)| v.expose_secret().clone()),
            "a different instant must produce a different signature"
        );
        assert_eq!(t.filename_hint.as_deref(), Some("file.bin"));
        assert!(t.expected_sha256.is_none());
    }

    fn bare_request(url: &str) -> EnqueueRequest {
        EnqueueRequest {
            url: url.to_owned(),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: None,
            priority_mode: PriorityMode::NormalSegmented,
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

    fn target(sha: Option<&str>) -> ResolvedCloudTarget {
        ResolvedCloudTarget {
            download_url: "https://cdn.example/blob".to_owned(),
            headers: BTreeMap::new(),
            expected_sha256: sha.map(str::to_owned),
            xet_hash: None,
            expected_size: None,
            filename_hint: Some("model.safetensors".to_owned()),
        }
    }

    const HF_LIKE_SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn cloud_sha256_arms_expected_checksum_for_hf_and_github_targets() {
        // `hf://` (X-Linked-Etag) and `gh://` (asset `digest: "sha256:..."`) both surface as
        // `ResolvedCloudTarget::expected_sha256`; the daemon must turn that into a checksum spec.
        for label in ["hf", "gh"] {
            let mut req = bare_request(&format!("{label}://owner/repo/file"));
            apply_resolved_cloud_target(&mut req, target(Some(HF_LIKE_SHA)));
            assert_eq!(req.url, "https://cdn.example/blob", "{label}");
            assert_eq!(
                req.filename.as_deref(),
                Some("model.safetensors"),
                "{label}"
            );
            assert_eq!(
                req.expected_checksum,
                Some(ChecksumSpec {
                    algo: ChecksumAlgo::Sha256,
                    hex: HF_LIKE_SHA.to_owned()
                }),
                "{label}"
            );
        }
    }

    #[test]
    fn caller_checksum_and_filename_take_precedence_and_missing_sha_stays_unset() {
        let mut req = bare_request("gh://o/r/a");
        req.filename = Some("mine.bin".to_owned());
        req.expected_checksum = Some(ChecksumSpec {
            algo: ChecksumAlgo::Blake3,
            hex: "ab".repeat(32),
        });
        apply_resolved_cloud_target(&mut req, target(Some(HF_LIKE_SHA)));
        assert_eq!(req.filename.as_deref(), Some("mine.bin"));
        assert_eq!(
            req.expected_checksum.as_ref().map(|c| c.algo),
            Some(ChecksumAlgo::Blake3)
        );

        let mut plain = bare_request("s3://b/k");
        apply_resolved_cloud_target(&mut plain, target(None));
        assert!(
            plain.expected_checksum.is_none(),
            "S3 has no provider digest"
        );
    }

    #[test]
    fn mirrors_become_one_file() {
        let lines =
            "https://a.test/x/My%20File.iso?a=1&b=2\n\n https://b.test/y.iso \nftp://c.test/z";
        let document = mirror_document(lines).expect("document");
        let parsed = parse_metalink(document.as_bytes()).expect("parsed");
        let [file] = parsed.files.as_slice() else {
            panic!("one file: {parsed:?}");
        };
        assert_eq!(file.name, "My File.iso");
        let urls: Vec<_> = file.mirrors.iter().map(|m| m.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://a.test/x/My%20File.iso?a=1&b=2",
                "https://b.test/y.iso"
            ]
        );
        assert!(mirror_document("ftp://c.test/z\n").is_err());
    }

    #[test]
    fn base64_rejects_mid_stream_padding_and_non_canonical_shapes() {
        assert_eq!(
            decode_base64_std("TWFu").as_deref(),
            Some(b"Man".as_slice())
        );
        assert_eq!(decode_base64_std("TWE=").as_deref(), Some(b"Ma".as_slice()));
        assert_eq!(decode_base64_std("TQ==").as_deref(), Some(b"M".as_slice()));
        assert_eq!(
            decode_base64_std("TWFu\nTWE=").as_deref(),
            Some(b"ManMa".as_slice())
        );
        // Padding before the final quantum must be rejected.
        assert!(decode_base64_std("TQ==TWFu").is_none());
        assert!(decode_base64_std("TWE=TWFu").is_none());
        assert!(decode_base64_std("TQ==TQ==").is_none());
        // `=` in the wrong slot, bad alphabet, bad length, empty.
        assert!(decode_base64_std("T=Fu").is_none());
        assert!(decode_base64_std("TW=u").is_none());
        assert!(decode_base64_std("TW-u").is_none());
        assert!(decode_base64_std("TWF").is_none());
        assert!(decode_base64_std("").is_none());
        assert!(decode_base64_std("====").is_none());
    }

    #[test]
    fn base64_enforces_the_size_cap_before_allocating() {
        let huge = "A".repeat(MAX_TORRENT_B64_BYTES + 4);
        assert!(decode_base64_std(&huge).is_none());
    }

    #[test]
    fn bind_interface_validation() {
        assert!(validate_bind_interface("eth0").is_ok());
        assert!(validate_bind_interface("10.8.0.2").is_ok());
        assert!(validate_bind_interface(&"x".repeat(MAX_BIND_INTERFACE_BYTES)).is_ok());
        assert!(validate_bind_interface(&"x".repeat(MAX_BIND_INTERFACE_BYTES + 1)).is_err());
        assert!(validate_bind_interface("tun0\n").is_err());
        assert!(validate_bind_interface("tun\u{0}0").is_err());
        assert!(validate_bind_interface("tun\u{7f}").is_err());
    }

    #[test]
    fn direct_urls_are_validated_and_credentials_never_survive() {
        let ok = validate_direct_transfer_url("sftp://alice@host.example:2222/pub/file.bin")
            .expect("sftp");
        assert_eq!(ok.scheme, "sftp");
        assert_eq!(ok.sanitized_origin, "sftp://host.example:2222/pub/file.bin");
        assert_eq!(ok.filename, "file.bin");
        let ftps = validate_direct_transfer_url("ftps://bob@host.example/a/b.iso").expect("ftps");
        assert_eq!(
            (ftps.scheme, ftps.sanitized_origin.as_str()),
            ("ftps", "ftps://host.example/a/b.iso")
        );
        let ftp = validate_direct_transfer_url("ftp://host.example/a/b.iso").expect("ftp");
        assert_eq!(ftp.scheme, "ftp");
        for bad in [
            "sftp://user:SUPERSECRET@example.com/file.bin",
            "ftp://user:SUPERSECRET@example.com/file.bin",
            "ftps://user:SUPERSECRET@example.com/file.bin",
            "sftp://host/dir/",
            "sftp://host/",
            "sftp://host/a\r\nb.bin",
            "ftp://host/a\0b.bin",
            "sftp://host/%2e%2e",
            "sftp://host/dir/..",
            "http://host/file.bin",
        ] {
            let err = validate_direct_transfer_url(bad).expect_err(bad);
            assert!(
                !err.envelope.error.message.contains("SUPERSECRET"),
                "error text must never echo credentials: {}",
                err.envelope.error.message
            );
        }
    }
}
