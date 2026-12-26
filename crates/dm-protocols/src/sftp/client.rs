//! Pure-Rust SFTP download client (`russh 0.66.2` + `russh-sftp 4.0.0`) with
//! strict host-key verification before credential transmission, SSRF protection,
//! offset resume, OS MOTW, and non-clobbering atomic rename (`ADR-023`, `T26`).

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dm_core::error::NetError;
use dm_core::traits::DnsResolver;
use dm_net::connector::{SecureRawConnector, TlsRootPolicy, enforce_binding_policy};
use dm_net::dns::SystemDnsResolver;
use dm_platform::{NetworkBindingPolicy, OriginMetadata, PlatformError, apply_motw, probe_volume};
use dm_protocol::v1::ProxySpec;
use dm_protocol::{PARTIAL_FILE_EXTENSION, Redacted};
use russh::client::{self, AuthResult, Config, Handler};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh_sftp::client::{SftpSession, error::Error as SessionError};
use russh_sftp::protocol::OpenFlags;
use tokio::io::AsyncSeekExt as _;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::hooks::{Hooks, check_end};
use crate::sftp::known_hosts::{HostKeyCheck, KnownHostsStore};

const DEFAULT_SFTP_PORT: u16 = 22;
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_BUF_BYTES: usize = 64 * 1024;

/// Parsed `sftp://[user@]host[:port]/path` descriptor (passwords in URLs forbidden).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSftpUrl {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub remote_path: String,
    pub filename: String,
}

impl ParsedSftpUrl {
    /// Sanitized URI for OS MOTW metadata (zero credentials or query tokens).
    pub fn sanitized_origin_uri(&self) -> String {
        if self.port == DEFAULT_SFTP_PORT {
            format!("sftp://{}{}", self.host, self.remote_path)
        } else {
            format!("sftp://{}:{}{}", self.host, self.port, self.remote_path)
        }
    }
}

/// Authentication method provided from `SecretVault` (never stored in SQLite/URLs).
#[derive(Debug, Clone)]
pub enum SftpAuth {
    Password {
        username: String,
        password: Redacted<String>,
    },
    PrivateKey {
        username: String,
        private_key_openssh: Redacted<String>,
        passphrase: Option<Redacted<String>>,
    },
}

/// Configuration for [`SftpClient::download`].
#[derive(Debug, Clone)]
pub struct SftpDownloadConfig {
    pub auth: SftpAuth,
    pub allow_private_network: bool,
    pub resume: bool,
    pub overwrite_existing: bool,
    pub connect_timeout: Duration,
    pub origin_timestamp_secs: u64,
    pub network_binding: NetworkBindingPolicy,
    pub proxy: Option<ProxySpec>,
    pub hooks: Hooks,
}

/// Completion telemetry returned by [`SftpClient::download`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpDownloadReport {
    pub final_path: PathBuf,
    pub total_bytes: u64,
    pub resumed_from_offset: u64,
    pub host_key_fingerprint: String,
}

/// Errors produced by SFTP parsing, host-key checks, auth, or transfer.
#[derive(Debug, thiserror::Error)]
pub enum SftpError {
    #[error("invalid sftp URL: {0}")]
    InvalidUrl(String),
    #[error("SFTP host blocked by SSRF policy: {0}")]
    SsrfBlocked(String),
    #[error(
        "unknown SSH host key for {host}:{port} ({key_type} {sha256_fingerprint}) — explicit TOFU approval required"
    )]
    UnknownHostKey {
        host: String,
        port: u16,
        key_type: String,
        sha256_fingerprint: String,
        key_openssh: String,
    },
    #[error(
        "SSH host key MISMATCH (possible MITM!) for {host}:{port}: pinned {expected_fingerprint}, presented {presented_fingerprint}"
    )]
    HostKeyMismatch {
        host: String,
        port: u16,
        expected_fingerprint: String,
        presented_fingerprint: String,
    },
    #[error("The server asks for a name and a password, or does not accept the ones it got")]
    AuthFailed,
    #[error(transparent)]
    Net(NetError),
    #[error("SSH private key error: {0}")]
    KeyError(String),
    #[error("SFTP protocol error: {0}")]
    Protocol(String),
    #[error("destination already exists: {0}")]
    DestinationExists(PathBuf),
    #[error("platform error: {0}")]
    Platform(#[from] PlatformError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("VPN kill-switch triggered: {0}")]
    KillSwitch(String),
    #[error("cancelled")]
    Cancelled,
}

impl From<NetError> for SftpError {
    fn from(err: NetError) -> Self {
        match err {
            NetError::SsrfBlocked(msg) => Self::SsrfBlocked(msg),
            NetError::VpnKillSwitchTriggered(msg) => Self::KillSwitch(msg),
            other => Self::Net(other),
        }
    }
}

impl From<russh::Error> for SftpError {
    fn from(err: russh::Error) -> Self {
        use russh::Error::{
            ConnectionTimeout, Disconnect, HUP, IO, InactivityTimeout, KeepaliveTimeout, SendError,
        };
        match err {
            ConnectionTimeout | Disconnect | HUP | IO(_) | InactivityTimeout | KeepaliveTimeout
            | SendError => Self::Net(NetError::Transport(err.to_string())),
            other => Self::Protocol(other.to_string()),
        }
    }
}

impl From<SessionError> for SftpError {
    fn from(err: SessionError) -> Self {
        match err {
            SessionError::IO(_) | SessionError::Timeout => {
                Self::Net(NetError::Transport(err.to_string()))
            }
            other => Self::Protocol(other.to_string()),
        }
    }
}

/// Parses and validates an `sftp://[user@]host[:port]/path` URL, rejecting
/// embedded passwords, control characters, and empty paths.
pub fn parse_sftp_url(raw: &str) -> Result<ParsedSftpUrl, SftpError> {
    if raw.is_empty() || raw.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(SftpError::InvalidUrl(
            "empty or control-char sftp URL".to_owned(),
        ));
    }
    let parsed = Url::parse(raw).map_err(|e| SftpError::InvalidUrl(e.to_string()))?;
    if parsed.scheme() != "sftp" {
        return Err(SftpError::InvalidUrl("expected sftp:// scheme".to_owned()));
    }
    if parsed.password().is_some() {
        return Err(SftpError::InvalidUrl(
            "plaintext password embedded in sftp:// URL is forbidden; use SecretVault".to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| SftpError::InvalidUrl("missing host".to_owned()))?
        .to_owned();
    let port = parsed.port().unwrap_or(DEFAULT_SFTP_PORT);
    let username = if parsed.username().is_empty() {
        None
    } else {
        Some(parsed.username().to_owned())
    };
    let remote_path = parsed.path().to_owned();
    if remote_path.is_empty() || remote_path == "/" || remote_path.ends_with('/') {
        return Err(SftpError::InvalidUrl(
            "remote path must reference a file".to_owned(),
        ));
    }
    let raw_file = remote_path.rsplit('/').next().unwrap_or("download");
    let filename = crate::metalink::validate_metalink_filename(raw_file)
        .map_err(|e| SftpError::InvalidUrl(format!("unsafe remote filename: {e}")))?;

    Ok(ParsedSftpUrl {
        host,
        port,
        username,
        remote_path,
        filename,
    })
}

struct StrictHostKeyHandler {
    host: String,
    port: u16,
    known_hosts: KnownHostsStore,
    verdict: Arc<Mutex<Option<HostKeyCheck>>>,
}

impl Handler for StrictHostKeyHandler {
    type Error = russh::Error;

    fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> impl std::future::Future<Output = Result<bool, Self::Error>> + Send {
        let pk = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => cert.public_key().clone().into(),
        };
        let check = self.known_hosts.check(&self.host, self.port, &pk);
        let accepted = matches!(check, HostKeyCheck::Trusted { .. });
        if let Ok(mut slot) = self.verdict.lock() {
            *slot = Some(check);
        }
        std::future::ready(Ok(accepted))
    }
}

/// Pure-Rust SFTP download client backed by `russh` + `russh-sftp`.
#[derive(Clone)]
pub struct SftpClient {
    known_hosts: KnownHostsStore,
    resolver: Arc<dyn DnsResolver>,
}

impl std::fmt::Debug for SftpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpClient")
            .field("known_hosts", &self.known_hosts)
            .finish_non_exhaustive()
    }
}

impl SftpClient {
    pub fn new(known_hosts: KnownHostsStore) -> Self {
        Self::with_resolver(known_hosts, Arc::new(SystemDnsResolver::default()))
    }

    pub fn with_resolver(known_hosts: KnownHostsStore, resolver: Arc<dyn DnsResolver>) -> Self {
        Self {
            known_hosts,
            resolver,
        }
    }

    pub const fn known_hosts(&self) -> &KnownHostsStore {
        &self.known_hosts
    }

    /// Downloads a remote SFTP file safely into `dest_dir`:
    /// 1. Validates URL + connect-time SSRF.
    /// 2. Verifies SSH host key STRICTLY before transmitting any credentials.
    /// 3. Streams bytes into `<filename>.ddpart` (resuming if requested).
    /// 4. Applies OS MOTW (sanitized URL) and renames via `rename_noreplace`.
    #[allow(clippy::too_many_lines)]
    pub async fn download(
        &self,
        raw_url: &str,
        dest_dir: &Path,
        cfg: SftpDownloadConfig,
        cancel: CancellationToken,
    ) -> Result<SftpDownloadReport, SftpError> {
        let target = parse_sftp_url(raw_url)?;
        if cancel.is_cancelled() {
            return Err(SftpError::Cancelled);
        }
        enforce_binding_policy(&cfg.network_binding)
            .map_err(|e| SftpError::KillSwitch(e.to_string()))?;

        let connector = SecureRawConnector::with_rules(
            Arc::clone(&self.resolver),
            cfg.proxy.clone(),
            cfg.allow_private_network,
            cfg.connect_timeout.max(Duration::from_millis(100)),
            cfg.network_binding.clone(),
            &TlsRootPolicy::PlatformVerifier,
        )?;

        fs::create_dir_all(dest_dir)?;
        let volume = probe_volume(dest_dir)?;
        let final_path = dest_dir.join(&target.filename);
        if !cfg.overwrite_existing && fs::symlink_metadata(&final_path).is_ok() {
            return Err(SftpError::DestinationExists(final_path));
        }
        let mut part_os = final_path.as_os_str().to_os_string();
        part_os.push(".");
        part_os.push(PARTIAL_FILE_EXTENSION);
        let part_path = PathBuf::from(part_os);

        let tcp = connector.dial(&target.host, target.port).await?;
        let verdict = Arc::new(Mutex::new(None));
        let handler = StrictHostKeyHandler {
            host: target.host.clone(),
            port: target.port,
            known_hosts: self.known_hosts.clone(),
            verdict: Arc::clone(&verdict),
        };
        let ssh_cfg = Arc::new(Config {
            inactivity_timeout: Some(DEFAULT_CONNECT_TIMEOUT * 3),
            ..Config::default()
        });

        let mut session = match client::connect_stream(ssh_cfg, tcp, handler).await {
            Ok(s) => s,
            Err(err) => {
                // Convert rejected host key into explicit structured error BEFORE any auth was sent.
                if let Ok(guard) = verdict.lock()
                    && let Some(ref check) = *guard
                {
                    match check {
                        HostKeyCheck::Unknown {
                            host,
                            port,
                            key_type,
                            sha256_fingerprint,
                            key_openssh,
                        } => {
                            return Err(SftpError::UnknownHostKey {
                                host: host.clone(),
                                port: *port,
                                key_type: key_type.clone(),
                                sha256_fingerprint: sha256_fingerprint.clone(),
                                key_openssh: key_openssh.clone(),
                            });
                        }
                        HostKeyCheck::Mismatch {
                            host,
                            port,
                            expected_fingerprint,
                            presented_fingerprint,
                        } => {
                            return Err(SftpError::HostKeyMismatch {
                                host: host.clone(),
                                port: *port,
                                expected_fingerprint: expected_fingerprint.clone(),
                                presented_fingerprint: presented_fingerprint.clone(),
                            });
                        }
                        HostKeyCheck::Trusted { .. } => {}
                    }
                }
                return Err(err.into());
            }
        };

        let Some(HostKeyCheck::Trusted {
            sha256_fingerprint: host_key_fingerprint,
        }) = verdict.lock().ok().and_then(|g| g.clone())
        else {
            return Err(SftpError::Protocol(
                "SSH session completed without trusted host-key verdict".to_owned(),
            ));
        };

        // Authenticate ONLY after host key is verified as Trusted.
        let auth_res = match &cfg.auth {
            SftpAuth::Password { username, password } => {
                session
                    .authenticate_password(username.as_str(), password.expose_secret())
                    .await?
            }
            SftpAuth::PrivateKey {
                username,
                private_key_openssh,
                passphrase,
            } => {
                let pass = passphrase.as_ref().map(|p| p.expose_secret().as_str());
                let key = decode_secret_key(private_key_openssh.expose_secret(), pass)
                    .map_err(|e| SftpError::KeyError(e.to_string()))?;
                let hash_alg = session.best_supported_rsa_hash().await?.flatten();
                let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg);
                session
                    .authenticate_publickey(username.as_str(), key_with_alg)
                    .await?
            }
        };
        if !matches!(auth_res, AuthResult::Success) {
            return Err(SftpError::AuthFailed);
        }

        let channel = session.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        let sftp = SftpSession::new(channel.into_stream()).await?;

        let meta = sftp.metadata(&target.remote_path).await?;
        if let (Some(max_fs), Some(remote_size)) = (volume.max_file_size, meta.size)
            && remote_size > max_fs
        {
            return Err(SftpError::Platform(PlatformError::Unsupported(format!(
                "remote SFTP file size {remote_size} exceeds volume limit {max_fs}"
            ))));
        }

        let mut remote_file = sftp
            .open_with_flags(&target.remote_path, OpenFlags::READ)
            .await?;

        let resume_offset = if cfg.resume && part_path.is_file() {
            let local_len = fs::metadata(&part_path)?.len();
            if meta.size.is_some_and(|sz| local_len < sz) {
                local_len
            } else {
                0
            }
        } else {
            0
        };

        let out = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(resume_offset == 0)
            .open(&part_path)?;
        if resume_offset > 0 {
            remote_file
                .seek(std::io::SeekFrom::Start(resume_offset))
                .await
                .map_err(|e| SftpError::Protocol(e.to_string()))?;
        }

        let mut write_pos = resume_offset;
        let mut buf = vec![0u8; STREAM_BUF_BYTES];
        loop {
            cfg.hooks.report(write_pos, meta.size);
            let n = cfg
                .hooks
                .read(&mut remote_file, &mut buf, &cancel)
                .await
                .ok_or(SftpError::Cancelled)??;
            if n == 0 {
                break;
            }
            dm_platform::write_all_at_offset(&out, write_pos, &buf[..n])?;
            write_pos = write_pos.saturating_add(n as u64);
        }
        check_end(write_pos, meta.size)?;
        out.sync_all()?;
        drop(out);

        let ts = if cfg.origin_timestamp_secs == 0 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        } else {
            cfg.origin_timestamp_secs
        };
        let motw = OriginMetadata {
            host_url: target.sanitized_origin_uri(),
            referrer_url: None,
            timestamp_secs: ts,
        };
        if let Err(err) = apply_motw(&part_path, &motw)
            && volume.supports_motw
        {
            return Err(SftpError::Platform(err));
        }

        if cfg.overwrite_existing {
            dm_platform::rename_replace(&part_path, &final_path)?;
        } else {
            dm_platform::rename_noreplace(&part_path, &final_path)?;
        }
        let _ = dm_platform::sync_parent_dir(&final_path);

        Ok(SftpDownloadReport {
            final_path,
            total_bytes: write_pos,
            resumed_from_offset: resume_offset,
            host_key_fingerprint,
        })
    }
}
