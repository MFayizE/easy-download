//! Pure-Rust FTPS driver (`suppaftp 13.1.0` with `tokio-rustls-aws-lc-rs`)
//! enforcing TLS by default (`OD-5.2`), strict CRLF/NUL command-argument
//! rejection (`RUSTSEC-2026-0271` defense-in-depth), connect-time SSRF checks,
//! `REST` offset resume, OS MOTW, and non-clobbering atomic rename (`T26`).

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dm_core::error::NetError;
use dm_core::traits::DnsResolver;
use dm_net::connector::{
    SecureRawConnector, TlsRootPolicy, build_rustls_client_config, dial_tcp_tuned,
    enforce_binding_policy,
};
use dm_net::dns::SystemDnsResolver;
use dm_net::ssrf::validate_ip;
use dm_platform::{NetworkBindingPolicy, OriginMetadata, PlatformError, apply_motw, probe_volume};
use dm_protocol::v1::ProxySpec;
use dm_protocol::{PARTIAL_FILE_EXTENSION, Redacted};
use suppaftp::Status;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream, ImplAsyncFtpStream};
use suppaftp::tokio_rustls::TlsConnector;
use suppaftp::types::FileType;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::hooks::{Hooks, check_end};

const DEFAULT_FTP_PORT: u16 = 21;
const DEFAULT_FTPS_PORT: u16 = 990;
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_BUF_BYTES: usize = 64 * 1024;

/// Parsed `ftps://` or `ftp://` URL (passwords inside URLs forbidden).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFtpUrl {
    pub implicit_tls: bool,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub remote_path: String,
    pub filename: String,
}

impl ParsedFtpUrl {
    /// Sanitized URI safe for OS MOTW (zero credentials).
    pub fn sanitized_origin_uri(&self) -> String {
        let scheme = if self.implicit_tls { "ftps" } else { "ftp" };
        let default_port = if self.implicit_tls {
            DEFAULT_FTPS_PORT
        } else {
            DEFAULT_FTP_PORT
        };
        if self.port == default_port {
            format!("{scheme}://{}{}", self.host, self.remote_path)
        } else {
            format!("{scheme}://{}:{}{}", self.host, self.port, self.remote_path)
        }
    }
}

/// Configuration for [`download_ftps`].
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct FtpsDownloadConfig {
    pub username: String,
    pub password: Redacted<String>,
    /// Explicit per-download opt-in required to allow plaintext unencrypted `ftp://` (`false` default).
    pub allow_plaintext_ftp: bool,
    pub allow_private_network: bool,
    pub resume: bool,
    pub overwrite_existing: bool,
    pub connect_timeout: Duration,
    pub tls_roots: TlsRootPolicy,
    pub origin_timestamp_secs: u64,
    pub network_binding: NetworkBindingPolicy,
    pub proxy: Option<ProxySpec>,
    pub hooks: Hooks,
}

impl Default for FtpsDownloadConfig {
    fn default() -> Self {
        Self {
            username: "anonymous".to_owned(),
            password: Redacted::new("anonymous@example.com".to_owned()),
            allow_plaintext_ftp: false,
            allow_private_network: false,
            resume: true,
            overwrite_existing: false,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            tls_roots: TlsRootPolicy::PlatformVerifier,
            origin_timestamp_secs: 0,
            network_binding: NetworkBindingPolicy::default(),
            proxy: None,
            hooks: Hooks::default(),
        }
    }
}

/// Completion telemetry returned by [`download_ftps`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpsDownloadReport {
    pub final_path: PathBuf,
    pub total_bytes: u64,
    pub resumed_from_offset: u64,
    pub tls_used: bool,
}

/// Errors produced by FTPS validation, TLS policy, CRLF guard, or transfer.
#[derive(Debug, thiserror::Error)]
pub enum FtpsError {
    #[error("invalid FTP(S) URL: {0}")]
    InvalidUrl(String),
    #[error("unsafe control character (CR/LF/NUL) rejected in FTP {field}")]
    UnsafeInput { field: &'static str },
    #[error("TLS required: plaintext ftp:// refused unless allow_plaintext_ftp=true ({0})")]
    TlsRequired(String),
    #[error("FTP(S) host blocked by SSRF policy: {0}")]
    SsrfBlocked(String),
    #[error("The server asks for a name and a password, or does not accept the ones it got")]
    LoginNeeded,
    #[error(transparent)]
    Net(NetError),
    #[error("FTP(S) protocol error: {0}")]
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

impl From<NetError> for FtpsError {
    fn from(err: NetError) -> Self {
        match err {
            NetError::SsrfBlocked(msg) => Self::SsrfBlocked(msg),
            NetError::VpnKillSwitchTriggered(msg) => Self::KillSwitch(msg),
            other => Self::Net(other),
        }
    }
}

impl From<suppaftp::FtpError> for FtpsError {
    fn from(err: suppaftp::FtpError) -> Self {
        match err {
            suppaftp::FtpError::ConnectionError(io)
                if io.kind() != std::io::ErrorKind::PermissionDenied =>
            {
                Self::Net(NetError::Transport(io.to_string()))
            }
            suppaftp::FtpError::UnexpectedResponse(response)
                if response.status == Status::NotLoggedIn =>
            {
                Self::LoginNeeded
            }
            other => Self::Protocol(other.to_string()),
        }
    }
}

/// Rejects `\r`, `\n`, and `\0` in any FTP command argument (defense-in-depth
/// alongside `suppaftp 13.1.0` patching `RUSTSEC-2026-0271`).
pub fn reject_ftp_crlf(field: &'static str, value: &str) -> Result<(), FtpsError> {
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
        return Err(FtpsError::UnsafeInput { field });
    }
    Ok(())
}

/// Parses and validates an `ftps://` or `ftp://` URL, rejecting CRLF/NUL and
/// plaintext passwords embedded in URLs.
pub fn parse_ftp_url(raw: &str) -> Result<ParsedFtpUrl, FtpsError> {
    reject_ftp_crlf("url", raw)?;
    if raw.is_empty() || raw.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(FtpsError::InvalidUrl(
            "empty or control-char FTP URL".to_owned(),
        ));
    }
    let parsed = Url::parse(raw).map_err(|e| FtpsError::InvalidUrl(e.to_string()))?;
    let implicit_tls = match parsed.scheme() {
        "ftps" => true,
        "ftp" => false,
        _ => {
            return Err(FtpsError::InvalidUrl(
                "expected ftps:// or ftp:// scheme".to_owned(),
            ));
        }
    };
    if parsed.password().is_some() {
        return Err(FtpsError::InvalidUrl(
            "plaintext password embedded in FTP URL is forbidden; use SecretVault".to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| FtpsError::InvalidUrl("missing host".to_owned()))?
        .to_owned();
    let port = parsed.port().unwrap_or(if implicit_tls {
        DEFAULT_FTPS_PORT
    } else {
        DEFAULT_FTP_PORT
    });
    let username = if parsed.username().is_empty() {
        None
    } else {
        reject_ftp_crlf("username", parsed.username())?;
        Some(parsed.username().to_owned())
    };
    let remote_path = parsed.path().to_owned();
    reject_ftp_crlf("remote_path", &remote_path)?;
    if remote_path.is_empty() || remote_path == "/" || remote_path.ends_with('/') {
        return Err(FtpsError::InvalidUrl(
            "remote path must reference a file".to_owned(),
        ));
    }
    let raw_file = remote_path.rsplit('/').next().unwrap_or("download");
    let filename = crate::metalink::validate_metalink_filename(raw_file)
        .map_err(|e| FtpsError::InvalidUrl(format!("unsafe remote filename: {e}")))?;

    Ok(ParsedFtpUrl {
        implicit_tls,
        host,
        port,
        username,
        remote_path,
        filename,
    })
}

/// Downloads a file via implicit FTPS (`ftps://`) or explicit `AUTH TLS` (`ftp://`).
/// Refuses plaintext `ftp://` unless `cfg.allow_plaintext_ftp == true`.
pub async fn download_ftps(
    raw_url: &str,
    dest_dir: &Path,
    cfg: FtpsDownloadConfig,
    cancel: CancellationToken,
) -> Result<FtpsDownloadReport, FtpsError> {
    download_ftps_with_resolver(
        raw_url,
        dest_dir,
        cfg,
        Arc::new(SystemDnsResolver::default()),
        cancel,
    )
    .await
}

/// Downloads a file via FTPS using a caller-provided [`DnsResolver`] (e.g. the
/// daemon's hot-swappable `SwitchableDnsResolver` with DoH + all-IPs SSRF check).
#[allow(clippy::too_many_lines)]
pub async fn download_ftps_with_resolver(
    raw_url: &str,
    dest_dir: &Path,
    cfg: FtpsDownloadConfig,
    resolver: Arc<dyn DnsResolver>,
    cancel: CancellationToken,
) -> Result<FtpsDownloadReport, FtpsError> {
    let target = parse_ftp_url(raw_url)?;
    reject_ftp_crlf("host", &target.host)?;
    reject_ftp_crlf("username", &cfg.username)?;
    reject_ftp_crlf("password", cfg.password.expose_secret())?;
    reject_ftp_crlf("remote_path", &target.remote_path)?;

    if cancel.is_cancelled() {
        return Err(FtpsError::Cancelled);
    }
    // Enforce VPN kill-switch BEFORE DNS/DoH resolution (zero leaked packets when NIC is down).
    let active_nic = enforce_binding_policy(&cfg.network_binding)
        .map_err(|e| FtpsError::KillSwitch(e.to_string()))?;

    let connector = SecureRawConnector::with_rules(
        resolver,
        cfg.proxy.clone(),
        cfg.allow_private_network,
        cfg.connect_timeout.max(Duration::from_millis(100)),
        cfg.network_binding.clone(),
        &cfg.tls_roots,
    )?;

    fs::create_dir_all(dest_dir)?;
    let volume = probe_volume(dest_dir)?;
    let final_path = dest_dir.join(&target.filename);
    if !cfg.overwrite_existing && fs::symlink_metadata(&final_path).is_ok() {
        return Err(FtpsError::DestinationExists(final_path));
    }
    let mut part_os = final_path.as_os_str().to_os_string();
    part_os.push(".");
    part_os.push(PARTIAL_FILE_EXTENSION);
    let part_path = PathBuf::from(part_os);

    let tcp = connector.dial(&target.host, target.port).await?;
    let tls_config = build_rustls_client_config(&cfg.tls_roots, &[])?;
    let tls_connector = AsyncRustlsConnector::from(TlsConnector::from(Arc::new(tls_config)));

    let (mut stream, tls_used) = if target.implicit_tls {
        let s = AsyncRustlsFtpStream::connect_secure_implicit_with_stream(
            tcp,
            tls_connector,
            &target.host,
        )
        .await?;
        (s, true)
    } else {
        let plain = ImplAsyncFtpStream::connect_with_stream(tcp).await?;
        match plain.into_secure(tls_connector, &target.host).await {
            Ok(secured) => (secured, true),
            Err(err) => {
                if !cfg.allow_plaintext_ftp {
                    return Err(FtpsError::TlsRequired(err.to_string()));
                }
                // Reconnect cleanly for explicit opt-in plaintext FTP (keeping NIC binding!).
                let tcp2 = connector.dial(&target.host, target.port).await?;
                let s = ImplAsyncFtpStream::connect_with_stream(tcp2).await?;
                (s, false)
            }
        }
    };

    // Guard passive data channel against hostile 227 PASV SSRF redirects AND NIC bypasses!
    stream.set_passive_nat_workaround(true);
    let data_nic = active_nic.clone();
    let data_policy = cfg.network_binding.clone();
    let data_allow_private = cfg.allow_private_network;
    let data_timeout = cfg.connect_timeout.max(Duration::from_millis(100));
    // Behind a proxy, the address in `data_addr` is the one of the proxy. Only the port counts.
    let behind_proxy = cfg
        .proxy
        .is_some()
        .then(|| (connector, target.host.clone()));
    stream = stream.passive_stream_builder(move |data_addr| {
        let nic = data_nic.clone();
        let policy = data_policy.clone();
        let behind_proxy = behind_proxy.clone();
        Box::pin(async move {
            if let Some((connector, host)) = behind_proxy {
                // A task of its own, as the library wants a future that is `Sync`.
                let port = data_addr.port();
                let dial = tokio::spawn(async move { connector.dial(&host, port).await });
                let data = dial.await.map_err(std::io::Error::other);
                return data
                    .and_then(|data| data.map_err(std::io::Error::other))
                    .map_err(suppaftp::FtpError::ConnectionError);
            }
            validate_ip(data_addr.ip(), data_allow_private).map_err(|e| {
                suppaftp::FtpError::ConnectionError(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("FTPS passive data IP blocked by SSRF policy: {e}"),
                ))
            })?;
            let _ = enforce_binding_policy(&policy).map_err(|e| {
                suppaftp::FtpError::ConnectionError(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    e.to_string(),
                ))
            })?;
            dial_tcp_tuned(data_addr, nic.as_ref(), data_timeout)
                .await
                .map_err(|e| {
                    suppaftp::FtpError::ConnectionError(std::io::Error::other(e.to_string()))
                })
        })
    });

    let effective_user = target.username.as_deref().unwrap_or(cfg.username.as_str());
    reject_ftp_crlf("username", effective_user)?;
    stream
        .login(effective_user, cfg.password.expose_secret())
        .await?;
    stream.transfer_type(FileType::Binary).await?;

    let remote_size = stream
        .size(&target.remote_path)
        .await
        .ok()
        .map(|sz| sz as u64);
    if let (Some(max_fs), Some(sz)) = (volume.max_file_size, remote_size)
        && sz > max_fs
    {
        return Err(FtpsError::Platform(PlatformError::Unsupported(format!(
            "remote FTPS file size {sz} exceeds volume limit {max_fs}"
        ))));
    }

    let resume_offset = if cfg.resume && part_path.is_file() {
        let local_len = fs::metadata(&part_path)?.len();
        if remote_size.is_some_and(|sz| local_len < sz) {
            local_len
        } else {
            0
        }
    } else {
        0
    };

    if resume_offset > 0 {
        let usize_off = usize::try_from(resume_offset).unwrap_or(0);
        if usize_off > 0 {
            stream.resume_transfer(usize_off).await?;
        }
    }

    let out = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(resume_offset == 0)
        .open(&part_path)?;

    let mut data_stream = stream.retr_as_stream(&target.remote_path).await?;
    let mut write_pos = resume_offset;
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    loop {
        cfg.hooks.report(write_pos, remote_size);
        let n = cfg
            .hooks
            .read(&mut data_stream, &mut buf, &cancel)
            .await
            .ok_or(FtpsError::Cancelled)??;
        if n == 0 {
            break;
        }
        dm_platform::write_all_at_offset(&out, write_pos, &buf[..n])?;
        write_pos = write_pos.saturating_add(n as u64);
    }
    check_end(write_pos, remote_size)?;
    data_stream.finish().await?;
    let _ = stream.quit().await;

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
        return Err(FtpsError::Platform(err));
    }

    if cfg.overwrite_existing {
        dm_platform::rename_replace(&part_path, &final_path)?;
    } else {
        dm_platform::rename_noreplace(&part_path, &final_path)?;
    }
    let _ = dm_platform::sync_parent_dir(&final_path);

    Ok(FtpsDownloadReport {
        final_path,
        total_bytes: write_pos,
        resumed_from_offset: resume_offset,
        tls_used,
    })
}
