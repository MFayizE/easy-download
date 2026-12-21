//! Phase 5 M5.4 daemon protocol handlers (`Metalink`, `BitTorrent`, `SFTP TOFU`,
//! `DoH`, `NIC binding`, fail-closed `VPN kill-switch`, and `SecretVault`-backed
//! unified scheme dispatch for `sftp://`, `ftps://`, `ftp://`, `s3://`, `hf://`, `gh://`).

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use dm_core::traits::MetadataStore as _;
use dm_db::{NewDownloadRecord, SqliteStore};
use dm_ipc::ApiError;
use dm_net::{
    CLOUDFLARE_BOOTSTRAP_IPS, CLOUDFLARE_DOH_ENDPOINT, DnsMode, QUAD9_BOOTSTRAP_IPS,
    QUAD9_DOH_ENDPOINT, SecureHttpTransport, validate_doh_config,
};
use dm_platform::{AppMode, NetworkBindingPolicy, NetworkInterface, list_network_interfaces};
use dm_postproc::vault::{SecretKind, SecretVault};
use dm_protocol::v1::{
    DnsModeDto, DownloadState, EnqueueResponse, MetalinkEnqueueRequest, NetworkInterfaceDto,
    NetworkSettingsDto, PriorityMode, SftpApproveHostKeyRequest, SftpApproveHostKeyResponse,
    TorrentEnqueueRequest,
};
use dm_protocol::{ErrorCode, Redacted};
use dm_protocols::cloud::github::resolve_github_release_asset;
use dm_protocols::cloud::hf::resolve_hf_uri;
use dm_protocols::cloud::s3::{
    SigV4Credentials, build_s3_endpoint_url, build_signed_s3_headers, parse_s3_uri,
};
use dm_protocols::ftps::{FtpsDownloadConfig, download_ftps_with_resolver};
use dm_protocols::metalink::{MultiMirrorSwarm, SwarmConfig, parse_metalink};
use dm_protocols::sftp::{
    KnownHostsMode, KnownHostsStore, SftpAuth, SftpClient, SftpDownloadConfig,
};
use dm_protocols::torrent::{
    TorrentDownloadConfig, TorrentEngine, TorrentNetworkPolicy, parse_magnet_uri,
    parse_torrent_bytes,
};
use http::StatusCode;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

pub const NETWORK_SETTINGS_DB_KEY: &str = "network_settings_v1";

/// Daemon-owned Phase 5 protocol, DoH, NIC binding, and SFTP `known_hosts` state.
pub struct DaemonProtocols {
    transport: Arc<SecureHttpTransport>,
    known_hosts: Arc<KnownHostsStore>,
    settings: RwLock<NetworkSettingsDto>,
    default_dest_dir: PathBuf,
}

impl DaemonProtocols {
    pub async fn new(
        store: &SqliteStore,
        transport: Arc<SecureHttpTransport>,
        config_dir: &Path,
        default_dest_dir: PathBuf,
        portable: bool,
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

    #[allow(clippy::too_many_lines)]
    pub async fn enqueue_metalink(
        &self,
        store: &Arc<SqliteStore>,
        req: MetalinkEnqueueRequest,
        cancel: CancellationToken,
    ) -> Result<EnqueueResponse, ApiError> {
        let input = req.xml_or_url.trim();
        if input.is_empty() {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "xml_or_url must not be empty",
            ));
        }
        let xml_bytes = if input.starts_with("http://") || input.starts_with("https://") {
            let resp = self
                .transport
                .get_bounded(
                    input,
                    BTreeMap::new(),
                    None,
                    None,
                    req.allow_private_network,
                    None,
                    1024 * 1024,
                    cancel.clone(),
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
        let origin_label = if input.starts_with("http") {
            input.to_owned()
        } else {
            format!("metalink://{}", first_file.name)
        };
        store
            .insert_download(NewDownloadRecord {
                id: Some(id.clone()),
                state: DownloadState::Queued,
                scheme: "metalink".to_owned(),
                original_url: origin_label.clone(),
                referrer_url: None,
                source_title: Some(first_file.name.clone()),
                filename: first_file.name.clone(),
                dest_dir: dest_dir.to_string_lossy().into_owned(),
                final_path: None,
                temp_path: None,
                total_bytes: first_file.size,
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                category: "metalink".to_owned(),
                tags: vec!["metalink".to_owned()],
                notes: String::new(),
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;

        let coord = MultiMirrorSwarm::new(
            (*self.transport).clone(),
            SwarmConfig {
                allow_private_network: req.allow_private_network,
                ..SwarmConfig::default()
            },
        );
        let doc_owned = doc.clone();
        let store_c = Arc::clone(store);
        let id_c = id.clone();
        tokio::spawn(async move {
            let mut last_err = None;
            for file in &doc_owned.files {
                let res = coord.download(file, &dest_dir, cancel.clone()).await;
                match res {
                    Ok(report) => {
                        let hash_hex = report
                            .verified_full_hash
                            .as_ref()
                            .map_or("", |h| h.hex.as_str());
                        let _ = store_c.mark_finalizing(&id_c, hash_hex).await;
                        let _ = store_c
                            .mark_completed(
                                &id_c,
                                &report.final_path.to_string_lossy(),
                                report.total_bytes,
                                hash_hex,
                            )
                            .await;
                    }
                    Err(e) => {
                        last_err = Some(e.to_string());
                        break;
                    }
                }
            }
            if let Some(msg) = last_err {
                let _ = store_c
                    .update_state(
                        &id_c,
                        DownloadState::Failed,
                        false,
                        Some(ErrorCode::InternalError),
                        Some(msg),
                    )
                    .await;
            }
        });

        Ok(EnqueueResponse {
            id,
            state: DownloadState::Queued,
            dedup_warning: None,
        })
    }

    pub async fn enqueue_torrent(
        &self,
        store: &Arc<SqliteStore>,
        req: TorrentEnqueueRequest,
        cancel: CancellationToken,
    ) -> Result<EnqueueResponse, ApiError> {
        let input = req.magnet_or_torrent_b64.trim();
        let meta = if input.starts_with("magnet:") {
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
            parse_torrent_bytes(&raw)
                .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?
        };
        let dest_dir = req
            .dest_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| self.default_dest_dir.clone(), PathBuf::from);
        let id = Uuid::now_v7().to_string();
        let display_name = meta.name.clone();
        let net_settings = self.current_settings();

        store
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
            .map_err(|e| ApiError::internal(e.to_string()))?;

        let engine = TorrentEngine::new((*self.transport).clone());
        let store_c = Arc::clone(store);
        let id_c = id.clone();
        let cfg = TorrentDownloadConfig {
            selected_files: req.selected_files,
            seed_ratio: req.seed_ratio.max(0.0),
            network: TorrentNetworkPolicy {
                bind_interface: net_settings.bind_interface,
                vpn_kill_switch: net_settings.vpn_kill_switch,
                allow_private_network: req.allow_private_network,
                allow_lan_peers: req.allow_lan_peers,
                ..TorrentNetworkPolicy::default()
            },
            ..TorrentDownloadConfig::default()
        };
        tokio::spawn(async move {
            match engine.download(&meta, &dest_dir, cfg, cancel).await {
                Ok(report) => {
                    let final_path = report
                        .landed_files
                        .first()
                        .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
                    let total = report
                        .bytes_from_webseeds
                        .saturating_add(report.bytes_from_peers);
                    let _ = store_c.mark_finalizing(&id_c, "").await;
                    let _ = store_c.mark_completed(&id_c, &final_path, total, "").await;
                }
                Err(e) => {
                    let _ = store_c
                        .update_state(
                            &id_c,
                            DownloadState::Failed,
                            false,
                            Some(ErrorCode::InternalError),
                            Some(e.to_string()),
                        )
                        .await;
                }
            }
        });

        Ok(EnqueueResponse {
            id,
            state: DownloadState::Queued,
            dedup_warning: None,
        })
    }

    /// Resolves `s3://`, `hf://`, or `gh://` into a signed/unauthenticated HTTPS URL + headers
    /// using credentials pulled strictly from `SecretVault` (zero plaintext secrets in SQLite).
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_cloud_uri(
        &self,
        raw_url: &str,
        vault: &dyn SecretVault,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> Result<(String, BTreeMap<String, Redacted<String>>, Option<String>), ApiError> {
        if raw_url.starts_with("hf://") {
            let tok = vault.get(&SecretKind::HfToken).ok().flatten();
            let resolved = resolve_hf_uri(
                &self.transport,
                raw_url,
                None,
                tok.as_ref(),
                allow_private_network,
                None,
                cancel,
            )
            .await
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            return Ok((
                resolved.download_url,
                resolved.headers,
                resolved.filename_hint,
            ));
        }
        if raw_url.starts_with("gh://") {
            let tok = vault.get(&SecretKind::GithubToken).ok().flatten();
            let resolved = resolve_github_release_asset(
                &self.transport,
                raw_url,
                None,
                tok.as_ref(),
                allow_private_network,
                None,
                cancel,
            )
            .await
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            return Ok((
                resolved.download_url,
                resolved.headers,
                resolved.filename_hint,
            ));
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
            let parsed = parse_s3_uri(raw_url)
                .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            let url = build_s3_endpoint_url(&parsed, None, "us-east-1", allow_private_network)
                .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
            let creds = SigV4Credentials {
                access_key_id: ak,
                secret_access_key: sk,
                session_token: None,
                region: "us-east-1".to_owned(),
                service: "s3".to_owned(),
            };
            let headers = build_signed_s3_headers(&url, &creds, "20261221T000000Z");
            let fname = parsed.key.rsplit('/').next().map(str::to_owned);
            return Ok((url.into(), headers, fname));
        }
        Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "unsupported cloud scheme",
        ))
    }

    /// Runs a direct `sftp://`, `ftps://`, or `ftp://` transfer pulling credentials from `SecretVault`.
    pub async fn run_direct_sftp_or_ftps(
        &self,
        raw_url: &str,
        dest_dir: &Path,
        vault: &dyn SecretVault,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> Result<(PathBuf, u64), ApiError> {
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
                return Err(ApiError::bad_request(
                    ErrorCode::Unauthorized,
                    "configure `ssh_private_key` or `sftp_password` in vault before SFTP downloads",
                ));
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
                    },
                    cancel,
                )
                .await
                .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;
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
                network_binding: binding,
                ..FtpsDownloadConfig::default()
            },
            self.transport.resolver(),
            cancel,
        )
        .await
        .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;
        Ok((report.final_path, report.total_bytes))
    }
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

    let bind_interface = dto.bind_interface.as_deref().and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else if let Ok(ip) = trimmed.parse::<IpAddr>() {
            Some(NetworkInterface::by_local_ip(ip))
        } else {
            Some(NetworkInterface::by_name(trimmed))
        }
    });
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
                        if let Err(err) = policy.check_kill_switch() {
                            if !tripped {
                                tripped = true;
                                warn!(error = %err, "VPN kill-switch triggered; pausing active downloads");
                                on_trip(err.to_string());
                            }
                        } else if tripped {
                            tripped = false;
                            info!("bound VPN interface recovered");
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

fn decode_base64_std(input: &str) -> Option<Vec<u8>> {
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
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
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
