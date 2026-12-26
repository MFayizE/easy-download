#![forbid(unsafe_code)]

mod curl_input;
#[cfg(feature = "receipt")]
mod receipt;
#[cfg(feature = "remote")]
mod remote_cert;
mod remotes;
mod signing_keys;
mod why;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
use dm_cli::tui::sanitize::sanitize_terminal_text as clean;
use dm_ipc::{IpcClient, IpcError};
use dm_platform::{AppDirs, AppMode, resolve_app_dirs};
use dm_protocol::Redacted;
use dm_protocol::v1::{
    CancelRequest, ChecksumAlgo, ChecksumSpec, DnsModeDto, DownloadEvent, DownloadState,
    EnqueueRequest, FilePresence, LinePlace, ListFilter, MetalinkEnqueueRequest,
    PluginInstallRequest, PluginInstallResponse, PriorityMode, ProxyScheme, ProxySettingsDto,
    ProxySpec, RefreshRequest, RelinkRequest, RemoteKeyCreateRequest, RemoteScope, ResumeRequest,
    SchemeOptions, SftpApproveHostKeyRequest, ShutdownRequest, SidecarInstallRequest,
    SidecarUpdateDto, SignatureStatus, StreamEnqueueRequest, StreamInspectRequest,
    StreamInspectResponse, StreamKind, TorrentEnqueueRequest, VaultWriteRequest, VerifyRequest,
};

#[derive(Debug, Parser)]
#[command(
    name = "downdeck",
    version,
    about = "Downdeck — thin command-line client for downdeck-daemon"
)]
struct Cli {
    /// Force portable mode rooted at `<DIR>` (`<DIR>/data/{db,config,logs,run}`).
    #[arg(long, global = true, value_name = "DIR")]
    portable: Option<PathBuf>,

    /// Emit deterministic machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,

    /// Suppress progress output; print IDs and errors only.
    #[arg(short, long, global = true)]
    quiet: bool,

    /// Fail instead of auto-spawning `downdeck-daemon` when stopped.
    #[arg(long, global = true)]
    no_autostart: bool,

    /// Talk to a remote `downdeck-daemon --listen-remote` over HTTPS + WSS instead of the local
    /// daemon: `https://host[:port]`, followed by the daemon's `--base-path` if it has one
    /// (plaintext `http://` is refused). The API key
    /// is read from an environment variable (see `--token-env`), never from the command line.
    #[arg(long, global = true, value_name = "HTTPS_URL")]
    remote: Option<String>,

    /// Name of the environment variable holding the remote API key (default
    /// `DOWNDECK_REMOTE_TOKEN`). Pass the variable NAME, never the key itself.
    #[arg(long, global = true, value_name = "ENV_NAME", requires = "remote")]
    token_env: Option<String>,

    /// Trust only the remote server certificate whose SHA-256 fingerprint is `<HEX>` (64 hex
    /// digits, optionally `sha256:`-prefixed or colon-separated). The pinned certificate must
    /// still be within its validity period and prove possession of its key. Without it the
    /// operating-system trust store is used.
    #[arg(long, global = true, value_name = "HEX", requires = "remote")]
    pin_sha256: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPriority {
    Normal,
    Sequential,
    Preview,
}

impl From<CliPriority> for PriorityMode {
    fn from(value: CliPriority) -> Self {
        match value {
            CliPriority::Normal => Self::NormalSegmented,
            CliPriority::Sequential => Self::Sequential,
            CliPriority::Preview => Self::HeadTailPreview,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPresence {
    Present,
    Missing,
    Relocated,
}

impl From<CliPresence> for FilePresence {
    fn from(value: CliPresence) -> Self {
        match value {
            CliPresence::Present => Self::Present,
            CliPresence::Missing => Self::Missing,
            CliPresence::Relocated => Self::Relocated,
        }
    }
}

#[derive(Debug, Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Commands {
    /// Enqueue one or more download URLs (use `-` to read newline-separated URLs from stdin).
    Add {
        /// One or more URLs or `magnet:` links (or `-` for stdin).
        urls: Vec<String>,

        /// Read a `curl` command, as browsers copy it, from standard input. Only `-` is accepted.
        #[arg(
            long,
            value_name = "-",
            allow_hyphen_values = true,
            conflicts_with_all = ["urls", "metalink", "torrent"]
        )]
        curl: Option<String>,

        /// Metalink `.meta4`/`.metalink` file path or HTTP(S) URL.
        #[arg(long, value_name = "PATH|URL")]
        metalink: Option<String>,

        /// BitTorrent `.torrent` file path or `magnet:` URI.
        #[arg(long, value_name = "PATH|MAGNET")]
        torrent: Option<String>,

        /// Comma-separated file indices for multi-file torrents (e.g. `0,2,5`).
        #[arg(long, value_name = "INDICES")]
        files: Option<String>,

        /// Share the torrent until this many times its size is uploaded, e.g. `1.5`. Without it,
        /// nothing is uploaded.
        #[arg(long, value_name = "RATIO", default_value_t = 0.0)]
        seed_ratio: f64,

        /// Explicitly allow plaintext unencrypted `ftp://` (off by default).
        #[arg(long)]
        allow_plaintext_ftp: bool,

        /// Custom S3/R2/GCS HTTPS endpoint override.
        #[arg(long, value_name = "URL")]
        s3_endpoint: Option<String>,

        /// S3 signing region override (e.g. `us-east-1`).
        #[arg(long, value_name = "REGION")]
        s3_region: Option<String>,

        /// Destination directory override.
        #[arg(short = 'o', long = "dir", value_name = "PATH")]
        dir: Option<PathBuf>,

        /// Destination filename override.
        #[arg(short = 'f', long = "filename", value_name = "NAME")]
        filename: Option<String>,

        /// Custom request header (`Key: Value`, repeatable; kept memory-only in daemon).
        #[arg(short = 'H', long = "header", value_name = "K:V")]
        headers: Vec<String>,

        /// Referer URL.
        #[arg(long, value_name = "URL")]
        referer: Option<String>,

        /// Proxy URL (`http://`, `https://`, `socks5://`, `socks5h://`).
        #[arg(long, value_name = "URL")]
        proxy: Option<String>,

        /// Expected integrity checksum (`blake3|sha256|sha512|md5:<hex>`).
        #[arg(long, value_name = "ALGO:HEX")]
        checksum: Option<String>,

        /// Range scheduling priority class.
        #[arg(long, value_enum, default_value_t = CliPriority::Normal)]
        priority: CliPriority,

        /// Maximum concurrent connections (`1..=16`).
        #[arg(long, value_name = "1..16")]
        max_conns: Option<u8>,

        /// Per-download bandwidth cap in bytes/sec (or suffixed like `10M`, `500K`).
        #[arg(long, value_name = "RATE")]
        max_bps: Option<String>,

        /// Explicitly allow loopback/RFC1918/private network targets.
        #[arg(long)]
        allow_private_network: bool,

        /// Enqueue in Paused state instead of starting immediately.
        #[arg(long)]
        paused: bool,

        /// Block until all enqueued downloads finish (or fail).
        #[arg(long)]
        wait: bool,
    },

    /// Pause one download or all active downloads cleanly (`dirty = 0`). A complete torrent is not
    /// shared any more.
    Pause {
        /// Download ID (omit with `--all`).
        id: Option<String>,
        /// Pause all active downloads.
        #[arg(long)]
        all: bool,
    },

    /// Resume a paused/failed download or all paused downloads.
    Resume {
        /// Download ID (omit with `--all`).
        id: Option<String>,
        /// Resume all paused downloads.
        #[arg(long)]
        all: bool,
        /// Discard partial progress and restart cleanly from byte 0. A complete or cancelled
        /// download is downloaded again.
        #[arg(long)]
        restart: bool,
        /// Share a complete torrent until this many times its size is uploaded, over all runs.
        #[arg(long, value_name = "RATIO", conflicts_with_all = ["all", "restart"])]
        seed_ratio: Option<f64>,
    },

    /// Put a download at another place of the waiting line.
    Move {
        /// Download ID.
        id: String,
        /// Next in the line. A paused download goes on.
        #[arg(long, conflicts_with_all = ["last", "before"])]
        first: bool,
        /// At the end of the line.
        #[arg(long, conflicts_with = "before")]
        last: bool,
        /// Right before this download.
        #[arg(long, value_name = "ID", required_unless_present_any = ["first", "last"])]
        before: Option<String>,
    },

    /// Limit the speed of one download, also while it runs.
    Limit {
        /// Download ID.
        id: String,
        /// Bytes per second (or with a suffix, such as `10M`, `500K`); `0` removes the limit.
        rate: String,
    },

    /// Cancel a download and remove its `.ddpart` file.
    Cancel {
        /// Download ID.
        id: String,
        /// Preserve the `.ddpart` file on disk.
        #[arg(long)]
        keep_partial: bool,
    },

    /// Take downloads out of the list. Complete files stay, unless you say otherwise.
    Remove {
        /// Download IDs.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Move the files to the recycle bin.
        #[arg(long)]
        trash: bool,
        /// Delete the files for good.
        #[arg(long, conflicts_with = "trash")]
        delete_files: bool,
    },

    /// 1-Click Expired Signed-URL Smart Refresh.
    Refresh {
        /// Download ID.
        id: String,
        /// Freshly signed URL.
        new_url: String,
        /// Optional updated headers (`Key: Value`, repeatable).
        #[arg(short = 'H', long = "header", value_name = "K:V")]
        headers: Vec<String>,
        /// Optional updated Referer URL.
        #[arg(long, value_name = "URL")]
        referer: Option<String>,
    },

    /// Re-link a moved file in permanent history (`Relocated`).
    Relink {
        /// Download ID.
        id: String,
        /// New filesystem path to the relocated file.
        new_path: PathBuf,
        /// Skip the BLAKE3 content check before re-linking (the file is trusted as-is).
        #[arg(long)]
        skip_blake3: bool,
    },

    /// Interactive terminal UI over the local daemon, or over `--remote` (refuses to run without a
    /// terminal; use `list --json` / `status --watch` in scripts).
    #[cfg(feature = "tui")]
    Tui,

    /// Show the swarm view of a BitTorrent download: peer count, byte totals and web seeds
    /// (peer addresses are only returned to local clients, never over `--remote`).
    Peers {
        /// Download ID.
        id: String,
    },

    /// Explain why a download is slow, from what it measured itself.
    Why {
        /// Download ID.
        id: String,
    },

    /// Save other `downdeck-daemon`s, such as one on a NAS, to hand downloads to them.
    Remotes {
        #[command(subcommand)]
        action: remotes::RemotesAction,
    },

    /// Give a download to a saved remote, which then downloads it itself.
    ///
    /// Only the address, the file name and the expected checksum are sent. The local download is
    /// paused once the remote has accepted it, and its partial file is kept.
    Handoff {
        /// Download ID.
        id: String,
        /// Label or ID of a saved remote (`downdeck remotes list`).
        remote: String,
        /// Also send this download's request headers and cookies to the remote. They may give
        /// access to your account on that site.
        #[arg(long)]
        send_headers: bool,
    },

    /// Let an AI assistant look at your downloads (Model Context Protocol on stdin and stdout).
    ///
    /// It can only read unless you add `--allow-write`. It can never delete or cancel downloads,
    /// change settings, or use your credentials, headers, cookies or private network.
    #[cfg(feature = "mcp")]
    Mcp {
        /// Also allow adding, pausing and resuming downloads.
        #[arg(long)]
        allow_write: bool,
        /// Let the assistant download only from this exact host. Repeatable.
        #[arg(long = "allow-host", value_name = "HOST", requires = "allow_write")]
        allow_hosts: Vec<String>,
    },

    /// Show daemon status or live single-download progress.
    Status {
        /// Optional download ID.
        id: Option<String>,
        /// Stream live WebSocket progress updates until Ctrl+C.
        #[arg(long)]
        watch: bool,
    },

    /// List downloads from SQLite history.
    List {
        /// Filter by state (`queued`, `running`, `paused`, `completed`, `failed`, ...).
        #[arg(long)]
        state: Option<String>,
        /// Filter by category.
        #[arg(long)]
        category: Option<String>,
        /// Maximum items to return.
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },

    /// Full-text search (`FTS5`) across permanent download history.
    Search {
        /// Search query (sanitized safely by `dm-db`).
        query: String,
        /// Filter by file presence on disk.
        #[arg(long, value_enum)]
        presence: Option<CliPresence>,
        /// Maximum items to return.
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },

    /// Display full metadata, checksums, and segment map for a download.
    Inspect {
        /// Download ID.
        id: String,
    },

    /// Re-compute and verify file integrity (`BLAKE3`, `SHA-256`, `SHA-512`, `MD5`).
    Verify {
        /// Download ID.
        id: String,
        /// Optional expected checksum (`algo:hex`).
        #[arg(long, value_name = "ALGO:HEX")]
        expected: Option<String>,
        /// Also check the minisign signature, from the `.minisig` file beside the download or the
        /// one found when it was downloaded.
        #[arg(long)]
        signature: bool,
        /// The `.minisig` file to check. Includes `--signature`.
        #[arg(long, value_name = "PATH")]
        minisig: Option<PathBuf>,
    },

    /// Manage the minisign keys that you trust. A signature by any other key is shown as
    /// "present, not verified".
    SigningKey {
        #[command(subcommand)]
        action: signing_keys::SigningKeyAction,
    },

    /// Export or check a signed receipt, which shows later changes to a download.
    #[cfg(feature = "receipt")]
    Receipt {
        #[command(subcommand)]
        action: receipt::ReceiptAction,
    },

    /// Manage the background `downdeck-daemon` process.
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },

    /// Explicitly register, inspect, or remove the browser Native Messaging host.
    NativeHost {
        #[command(subcommand)]
        action: NativeHostAction,
    },

    /// Manage SSH/SFTP host-key pins stored in app-owned `known_hosts`.
    Sftp {
        #[command(subcommand)]
        action: SftpAction,
    },

    /// Configure DNS-over-HTTPS (DoH), NIC binding, and VPN kill-switch.
    Net {
        #[command(subcommand)]
        action: NetAction,
    },

    /// Write-only secret vault commands (never prints secret values).
    Vault {
        #[command(subcommand)]
        action: VaultAction,
    },

    /// Manage the opt-in authenticated remote listener: API keys and its TLS certificate.
    Remote {
        #[command(subcommand)]
        action: RemoteAction,
    },

    /// Inspect and save HLS / DASH streams with the built-in engine.
    Stream {
        #[command(subcommand)]
        action: StreamAction,
    },
    /// Manage sandboxed WASM plugins (local daemon only; needs a daemon built with `plugins`).
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },
    /// Update an installed helper program, or return to the version before (local daemon only).
    Sidecar {
        #[command(subcommand)]
        action: SidecarAction,
    },
}

#[derive(Debug, Subcommand)]
enum SidecarAction {
    /// Ask the official release source for a newer version. Installs nothing.
    CheckUpdate {
        /// Helper name: `yt-dlp`, `deno` or another one with a managed install.
        name: String,
    },
    /// Show the available update; downloads, verifies and installs it only with `--yes`.
    Update {
        /// Helper name.
        name: String,
        /// Approve the shown version and install it.
        #[arg(long)]
        yes: bool,
    },
    /// Return to the version that the last update replaced.
    Rollback {
        /// Helper name.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum StreamAction {
    /// List the qualities and audio tracks of an on-demand HLS or DASH stream.
    Inspect {
        #[command(flatten)]
        source: StreamSource,
    },
    /// Save a stream as one `.mp4` with the built-in engine (no `FFmpeg`, no `yt-dlp`).
    Add {
        #[command(flatten)]
        source: StreamSource,
        /// Video quality id from `inspect` (default: the best supported one).
        #[arg(long)]
        variant: Option<u32>,
        /// Audio track id from `inspect` (default: the stream's default track).
        #[arg(long)]
        audio: Option<u32>,
        /// Destination directory override.
        #[arg(short = 'o', long = "dir", value_name = "PATH")]
        dir: Option<PathBuf>,
        /// Destination filename override.
        #[arg(short = 'f', long = "filename", value_name = "NAME")]
        filename: Option<String>,
        /// Block until the file is saved (or the download fails).
        #[arg(long)]
        wait: bool,
    },
}

#[derive(Debug, clap::Args)]
struct StreamSource {
    /// Playlist or manifest URL.
    url: String,
    /// Custom request header (`Key: Value`, repeatable; kept memory-only in daemon).
    #[arg(short = 'H', long = "header", value_name = "K:V")]
    headers: Vec<String>,
    /// Referer URL.
    #[arg(long, value_name = "URL")]
    referer: Option<String>,
    /// Proxy URL (`http://`, `https://`, `socks5://`, `socks5h://`).
    #[arg(long, value_name = "URL")]
    proxy: Option<String>,
    /// Explicitly allow loopback/RFC1918/private network targets.
    #[arg(long)]
    allow_private_network: bool,
}

#[derive(Debug, Subcommand)]
enum PluginAction {
    /// List installed plugins and re-verify their files.
    List,
    /// Show what a package asks for; installs it only with `--yes`.
    Install {
        /// Directory holding `manifest.json` and the `.wasm` file.
        dir: PathBuf,
        /// Allow a package without an Ed25519 signature (marked `unsigned`).
        #[arg(long)]
        allow_unsigned: bool,
        /// Approve the shown SHA-256 and capabilities and install.
        #[arg(long)]
        yes: bool,
    },
    /// Enable an installed plugin.
    Enable { id: String },
    /// Disable an installed plugin.
    Disable { id: String },
    /// Remove an installed plugin and its files.
    Remove { id: String },
    /// Re-verify an installed plugin (hash, permissions, signature); exits non-zero if not `ok`.
    Verify { id: String },
    /// Run an enabled `extract` plugin once on a URL and print what it returns.
    Extract { id: String, url: String },
}

#[derive(Debug, Subcommand)]
enum RemoteAction {
    /// Create, list and revoke remote API keys (local IPC only; never reachable remotely).
    Key {
        #[command(subcommand)]
        action: RemoteKeyAction,
    },
    /// Generate a self-signed TLS certificate for `downdeck-daemon --listen-remote`.
    #[cfg(feature = "remote")]
    Cert {
        #[command(subcommand)]
        action: RemoteCertAction,
    },
}

#[derive(Debug, Subcommand)]
enum RemoteKeyAction {
    /// Create a key. The secret is printed exactly once and can never be shown again.
    Create {
        /// Human-readable label (for example `phone` or `nas-ui`).
        #[arg(long)]
        label: String,
        /// Scope: `read` (default), `control` or `admin`.
        #[arg(long, default_value = "read")]
        scope: String,
    },
    /// List keys (ids, labels, scopes, timestamps — never secrets).
    List,
    /// Revoke a key by its 8-character id and evict every session it opened.
    Revoke {
        /// The `id8` shown by `create` / `list`.
        id8: String,
    },
}

#[cfg(feature = "remote")]
#[derive(Debug, Subcommand)]
enum RemoteCertAction {
    /// Write a fresh ECDSA P-256 self-signed certificate + key and print its SHA-256 fingerprint.
    Generate {
        /// Where to write the PEM certificate.
        #[arg(long)]
        out_cert: PathBuf,
        /// Where to write the PEM private key (owner-only permissions).
        #[arg(long)]
        out_key: PathBuf,
        /// Subject alternative name (DNS name or IP). Repeatable; default `localhost`, `127.0.0.1`, `::1`.
        #[arg(long = "san")]
        sans: Vec<String>,
        /// Overwrite existing output files.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SftpAction {
    /// Explicitly approve & pin an SSH host public key into app-owned `known_hosts`.
    ApproveHostKey {
        /// Remote hostname or IP.
        host: String,
        /// SSH port (default `22`).
        #[arg(long, default_value_t = 22)]
        port: u16,
        /// Full OpenSSH public key line (`ssh-ed25519 AAAA...`).
        key_openssh: String,
    },
}

#[derive(Debug, Subcommand)]
enum NetAction {
    /// List live OS network interfaces.
    Interfaces,
    /// Show active DoH, NIC binding, and VPN kill-switch settings.
    Status,
    /// Configure DNS mode (`system`, `cloudflare`, `quad9`, or `custom`).
    SetDoh {
        /// Mode: `system`, `cloudflare`, `quad9`, or `custom`.
        mode: String,
        /// Custom `https://` DoH endpoint (required for `custom`).
        #[arg(long)]
        endpoint: Option<String>,
        /// Explicit bootstrap IP address(es) (required for `custom`, repeatable).
        #[arg(long = "bootstrap-ip")]
        bootstrap_ips: Vec<String>,
    },
    /// Bind outbound traffic to a named OS interface or local IP (`clear` to unset).
    SetNic {
        /// Interface name, local IP, or `clear`.
        interface: String,
    },
    /// Send everything outside the own network through a proxy (`clear` to stop).
    ///
    /// Its password goes in the vault: `downdeck vault set proxy_password --stdin`.
    SetProxy {
        /// `http://`, `https://`, `socks5://`, or `socks5h://` (names are looked up by the proxy),
        /// then `[user@]host:port`. Or `clear`.
        address: String,
    },
    /// Let torrents ask the public table of peers, DHT (`on` | `off`).
    ///
    /// It is off anyway with a proxy, with an armed kill switch, and for private torrents.
    Dht {
        /// `on` or `off`.
        state: String,
    },
    /// Enable or disable the fail-closed VPN kill-switch (`on` | `off`).
    KillSwitch {
        /// `on` or `off`.
        state: String,
    },
}

#[derive(Debug, Subcommand)]
enum VaultAction {
    /// Store a secret in the write-only vault from `--stdin` or `--env <VAR>`.
    Set {
        /// Secret kind (`virustotal_api_key`, `webhook`, `archive_password`, `s3_access_key`, `s3_secret_key`, `hf_token`, `github_token`, `ssh_private_key`, `ssh_passphrase`, `sftp_password`, `ftp_password`, `proxy_password`, `site_login`).
        kind: String,
        /// Optional label (required for `webhook` and `archive_password`; for `site_login` the
        /// address of the site, and the secret is `name:password`).
        #[arg(long)]
        label: Option<String>,
        /// Read secret value from stdin.
        #[arg(long)]
        stdin: bool,
        /// Read secret value from named environment variable.
        #[arg(long, value_name = "VAR")]
        env: Option<String>,
    },
    /// Delete a secret from the vault.
    Delete {
        /// Secret kind.
        kind: String,
        /// Optional label (for `webhook`, `archive_password` or `site_login`).
        #[arg(long)]
        label: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum NativeHostAction {
    /// Inspect per-browser native messaging registration status (read-only).
    Status {
        /// Comma-separated browser list (`chrome,edge,firefox,brave,chromium`) or `all`.
        #[arg(long, default_value = "all")]
        browser: String,
        /// Override browser manifest directory (Tier C / test profiles).
        #[arg(long, value_name = "DIR")]
        manifest_dir: Option<PathBuf>,
    },
    /// Install native messaging manifests (prints exact plan; requires `--yes` to write).
    Install {
        /// Comma-separated browser list (`chrome,edge,firefox,brave,chromium`) or `all`.
        #[arg(long, default_value = "all")]
        browser: String,
        /// Override browser manifest directory (Tier C / test profiles).
        #[arg(long, value_name = "DIR")]
        manifest_dir: Option<PathBuf>,
        /// Extra Chromium extension ID (accepted only in dev builds).
        #[arg(long = "extension-id", value_name = "ID")]
        extension_ids: Vec<String>,
        /// Print the exact plan without making any changes.
        #[arg(long)]
        dry_run: bool,
        /// Confirm and apply the planned writes.
        #[arg(long)]
        yes: bool,
        /// Replace foreign same-name entries (off by default).
        #[arg(long)]
        force_replace: bool,
    },
    /// Remove Downdeck native messaging manifests (preserves foreign entries).
    Uninstall {
        /// Comma-separated browser list (`chrome,edge,firefox,brave,chromium`) or `all`.
        #[arg(long, default_value = "all")]
        browser: String,
        /// Override browser manifest directory (Tier C / test profiles).
        #[arg(long, value_name = "DIR")]
        manifest_dir: Option<PathBuf>,
        /// Print the exact plan without making any changes.
        #[arg(long)]
        dry_run: bool,
        /// Confirm and apply the planned removals.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DaemonAction {
    /// Start `downdeck-daemon` (detached by default, or `--foreground`).
    Start {
        #[arg(long)]
        foreground: bool,
    },
    /// Gracefully stop `downdeck-daemon`.
    Stop,
    /// Query daemon health status.
    Status,
}

/// Windows gives the first thread 1 MiB, which is not enough for `run` without optimisation.
const STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() -> ExitCode {
    let work = std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(start);
    match work.map(std::thread::JoinHandle::join) {
        Ok(Ok(code)) => code,
        // The thread has said what was wrong.
        Ok(Err(_)) => ExitCode::from(101),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn start() -> ExitCode {
    let cli = Cli::parse();
    // `downdeck tui` must not touch the daemon, spawn anything or write an escape sequence unless both
    // stdin and stdout are terminals.
    #[cfg(feature = "tui")]
    if matches!(cli.command, Commands::Tui)
        && let Err(e) = dm_cli::tui::require_tty()
    {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    if let Commands::Add {
        curl: Some(value), ..
    } = &cli.command
        && value != "-"
    {
        eprintln!("error: {}", curl_input::STDIN_ONLY);
        return ExitCode::from(2);
    }
    if let Commands::Remotes { action } = &cli.command
        && let Some(why) = action.key_problem()
    {
        eprintln!("error: {why}");
        return ExitCode::from(2);
    }
    #[cfg(feature = "mcp")]
    let mcp_options = match &cli.command {
        Commands::Mcp {
            allow_write,
            allow_hosts,
        } => match dm_cli::mcp::Options::new(*allow_write, allow_hosts) {
            Ok(options) => Some(options),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        },
        _ => None,
    };
    let remote_client = match prepare_remote(&cli) {
        Ok(client) => client,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };

    // `resolve_app_dirs` expects the full executable path (it calls `.parent()` internally).
    let exe_path = std::env::current_exe().ok();
    let dirs = match resolve_app_dirs(cli.portable.as_deref(), exe_path.as_deref()) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed resolving app dirs: {err}");
            return ExitCode::FAILURE;
        }
    };

    #[cfg(feature = "mcp")]
    if let Some(options) = mcp_options {
        dm_cli::mcp::serve(options, || connect_or_autostart(&dirs, !cli.no_autostart)).await;
        return ExitCode::SUCCESS;
    }

    let remote_mode = remote_client.is_some();
    match run(cli, dirs, remote_client).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            // Remote transport failures (TLS, connect) travel as `IpcError::Protocol`; its "IPC
            // protocol error:" prefix is noise for an operator talking to a remote daemon.
            let msg = if remote_mode {
                msg.strip_prefix("IPC protocol error: ").unwrap_or(&msg)
            } else {
                &msg
            };
            // Server-supplied error text must never reach the terminal raw.
            eprintln!("error: {}", clean(msg));
            ExitCode::FAILURE
        }
    }
}

/// `host[:port]` of a validated `--remote` URL (display only).
#[cfg(feature = "tui")]
fn remote_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| {
                u.port()
                    .map_or_else(|| h.to_owned(), |p| format!("{h}:{p}"))
            })
        })
        .unwrap_or_else(|| "remote".to_owned())
}

/// Human table of `downdeck peers`. Every server-supplied string goes through the sanitizer.
fn print_peers(p: &dm_protocol::v1::DownloadPeersResponse) {
    if !p.is_torrent {
        println!("{}  not a BitTorrent download", clean(&p.id));
        return;
    }
    println!(
        "{}  peers={} ({} connected)  from peers {} B  from web seeds {} B",
        clean(&p.id),
        p.peer_count,
        p.peers.iter().filter(|peer| peer.connected).count(),
        p.bytes_from_peers,
        p.bytes_from_webseeds
    );
    for w in &p.webseeds {
        println!(
            "  web seed  {:<40}  {:>12} B{}",
            clean(&w.host),
            w.bytes_downloaded,
            if w.evicted { "  evicted" } else { "" }
        );
    }
    for peer in &p.peers {
        println!(
            "  peer      {:<40}  {:>12} B  up {:>12} B{}",
            clean(&peer.addr),
            peer.bytes_downloaded,
            peer.bytes_uploaded,
            if peer.evicted { "  evicted" } else { "" }
        );
    }
    if p.peers_redacted {
        println!("  (peer IPs are visible to local clients only)");
    }
}

/// Default environment variable carrying the remote API key.
#[cfg(feature = "remote")]
const DEFAULT_TOKEN_ENV: &str = "DOWNDECK_REMOTE_TOKEN";

/// Subcommands that act on the LOCAL machine (daemon lifecycle, browser registration, the local
/// vault, local key/cert management) and therefore make no sense against `--remote`.
#[cfg(feature = "remote")]
fn local_only_subcommand(cmd: &Commands) -> Option<&'static str> {
    match cmd {
        Commands::Daemon { .. } => Some("daemon"),
        Commands::NativeHost { .. } => Some("native-host"),
        Commands::Vault { .. } => Some("vault"),
        Commands::Remote { .. } => Some("remote"),
        Commands::Plugin { .. } => Some("plugin"),
        Commands::Sidecar { .. } => Some("sidecar"),
        Commands::Sftp { .. } => Some("sftp"),
        Commands::Remotes { .. } => Some("remotes"),
        Commands::Handoff { .. } => Some("handoff"),
        Commands::SigningKey { .. } => Some("signing-key"),
        #[cfg(feature = "receipt")]
        Commands::Receipt {
            action: receipt::ReceiptAction::Verify { .. },
        } => Some("receipt verify"),
        #[cfg(feature = "mcp")]
        Commands::Mcp { .. } => Some("mcp"),
        _ => None,
    }
}

/// Validates `--remote` / `--token-env` / `--pin-sha256` and builds the HTTPS client, **before any
/// socket is opened** and before a local daemon could be auto-started.
#[cfg(feature = "remote")]
fn prepare_remote(cli: &Cli) -> Result<Option<IpcClient>, String> {
    use dm_ipc::{LeafPin, TlsPolicy};

    let Some(url) = cli.remote.as_deref() else {
        return Ok(None);
    };
    if let Some(name) = local_only_subcommand(&cli.command) {
        return Err(format!(
            "`downdeck {name}` manages this machine and cannot be combined with --remote \
             (it never touches the remote daemon); run it without --remote"
        ));
    }
    // 1. The URL first: plaintext `http://` must be refused even if no token is configured.
    IpcClient::validate_remote_url(url).map_err(|e| remote_error_text(&e))?;
    // 2. The trust policy.
    let policy = match cli.pin_sha256.as_deref() {
        Some(raw) => TlsPolicy::PinnedLeaf(
            raw.parse::<LeafPin>()
                .map_err(|e| format!("invalid --pin-sha256: {e}"))?,
        ),
        None => TlsPolicy::PlatformVerifier,
    };
    // 3. The key, from the environment only.
    let token = read_token_env(cli.token_env.as_deref().unwrap_or(DEFAULT_TOKEN_ENV))?;
    IpcClient::connect_remote(url, token, policy)
        .map(Some)
        .map_err(|e| remote_error_text(&e))
}

/// Remote validation / transport failures travel as `IpcError::Protocol`, whose "IPC protocol
/// error:" prefix is noise for an operator talking to a remote daemon.
#[cfg(feature = "remote")]
fn remote_error_text(e: &IpcError) -> String {
    match e {
        IpcError::Protocol(msg) => msg.clone(),
        other => other.to_string(),
    }
}

#[cfg(not(feature = "remote"))]
fn prepare_remote(cli: &Cli) -> Result<Option<IpcClient>, String> {
    if cli.remote.is_some() {
        return Err(
            "this build of downdeck was compiled without the `remote` feature; --remote is unavailable"
                .to_owned(),
        );
    }
    Ok(None)
}

/// Reads the API key from the environment variable called `name`. Neither the key nor (when it
/// looks like a key pasted by mistake) the argument is ever echoed.
#[cfg(feature = "remote")]
fn read_token_env(name: &str) -> Result<Redacted<String>, String> {
    let plausible_name = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with("ddk_")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !plausible_name {
        return Err(
            "--token-env expects the NAME of an environment variable (letters, digits and `_`), \
             not the API key itself; export the key in a variable and pass that variable's name"
                .to_owned(),
        );
    }
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => Ok(Redacted::new(v.trim().to_owned())),
        Ok(_) | Err(std::env::VarError::NotPresent) => Err(format!(
            "environment variable `{name}` is not set or empty; export the remote API key in it \
             (or choose another variable with --token-env <ENV_NAME>)"
        )),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!(
            "environment variable `{name}` does not contain valid Unicode"
        )),
    }
}

#[allow(clippy::too_many_lines)]
async fn run(cli: Cli, dirs: AppDirs, remote_client: Option<IpcClient>) -> Result<(), String> {
    if let Commands::Daemon { action } = cli.command {
        return handle_daemon_cmd(action, &dirs, cli.json, cli.quiet).await;
    }
    if let Commands::NativeHost { action } = cli.command {
        return handle_native_host_cmd(action, &dirs, cli.json);
    }
    #[cfg(feature = "remote")]
    if let Commands::Remote {
        action: RemoteAction::Cert { action },
    } = cli.command
    {
        // Pure local file generation: no daemon connection (and no autostart) is needed.
        return remote_cert::handle(action, cli.json);
    }

    #[cfg(feature = "receipt")]
    if let Commands::Receipt {
        action:
            receipt::ReceiptAction::Verify {
                receipt_path,
                file,
                signer,
            },
    } = &cli.command
    {
        return receipt::verify(
            &dirs,
            receipt_path,
            file.as_deref(),
            signer.as_deref(),
            cli.json,
        );
    }

    let curl = match &cli.command {
        Commands::Add { curl: Some(_), .. } => {
            let request = curl_input::read(io::stdin().lock())?;
            for warning in &request.warnings {
                eprintln!("warning: {warning}");
            }
            Some(request)
        }
        _ => None,
    };

    // `--remote` never touches (or auto-starts) a local daemon.
    let client = match remote_client {
        Some(client) => client,
        None => connect_or_autostart(&dirs, !cli.no_autostart).await?,
    };

    match cli.command {
        Commands::Stream {
            action: StreamAction::Inspect { source },
        } => {
            let found = client
                .inspect_stream(&stream_inspect_request(source)?)
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&found)?;
            } else {
                println!("{}", stream_report(&found));
            }
            Ok(())
        }
        Commands::Stream {
            action:
                StreamAction::Add {
                    source,
                    variant,
                    audio,
                    dir,
                    filename,
                    wait,
                },
        } => {
            let source = stream_inspect_request(source)?;
            let resp = client
                .enqueue_stream(&StreamEnqueueRequest {
                    url: source.url,
                    referrer_url: source.referrer_url,
                    headers: source.headers,
                    proxy: source.proxy,
                    allow_private_network: source.allow_private_network,
                    variant_id: variant,
                    audio_id: audio,
                    dest_dir: dir.map(|p| p.to_string_lossy().into_owned()),
                    filename,
                    source_title: None,
                    start_paused: false,
                    tags: Vec::new(),
                })
                .await
                .map_err(|e| e.to_string())?;
            if !wait {
                if cli.json {
                    print_json(&resp)?;
                } else {
                    println!("{}", resp.id);
                }
                return Ok(());
            }
            let detail = wait_until_terminal(&client, &resp.id, cli.quiet || cli.json).await?;
            if detail.summary.state != DownloadState::Completed {
                let msg = detail
                    .error_message
                    .unwrap_or_else(|| format!("ended in state {:?}", detail.summary.state));
                return Err(format!("download `{}` failed: {}", resp.id, clean(&msg)));
            }
            if cli.json {
                print_json(&detail)?;
            } else {
                println!(
                    "{}",
                    clean(detail.summary.final_path.as_deref().unwrap_or(""))
                );
            }
            Ok(())
        }
        Commands::Add {
            urls,
            curl: _,
            metalink,
            torrent,
            seed_ratio,
            files,
            allow_plaintext_ftp,
            s3_endpoint,
            s3_region,
            dir,
            mut filename,
            headers,
            referer,
            proxy,
            checksum,
            priority,
            max_conns,
            max_bps,
            allow_private_network,
            paused,
            wait,
        } => {
            let dest_dir = dir.map(|p| p.to_string_lossy().into_owned());
            let parsed_bps = max_bps.as_deref().map(parse_rate_bps).transpose()?;
            if let Some(ml) = metalink {
                let xml_or_url = if ml.starts_with("http://") || ml.starts_with("https://") {
                    ml
                } else {
                    std::fs::read_to_string(&ml)
                        .map_err(|e| format!("failed reading metalink `{ml}`: {e}"))?
                };
                let resp = client
                    .enqueue_metalink(&MetalinkEnqueueRequest {
                        xml_or_url,
                        dest_dir,
                        allow_private_network,
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                adjust_added(&client, &resp.id, parsed_bps, paused).await?;
                if cli.json {
                    print_json(&resp)?;
                } else {
                    println!("{}", resp.id);
                }
                return Ok(());
            }
            let (magnets, mut urls): (Vec<_>, Vec<_>) =
                urls.into_iter().partition(|url| is_magnet(url));
            let torrents: Vec<String> = torrent.into_iter().chain(magnets).collect();
            if !torrents.is_empty() {
                let selected_files = files
                    .as_deref()
                    .map(|raw| {
                        raw.split(',')
                            .map(|s| {
                                s.trim()
                                    .parse::<usize>()
                                    .map_err(|_| format!("invalid file index `{s}`"))
                            })
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?;
                for tor in torrents {
                    let magnet_or_torrent_b64 = if is_magnet(&tor) {
                        tor
                    } else {
                        let bytes = std::fs::read(&tor)
                            .map_err(|e| format!("failed reading torrent `{tor}`: {e}"))?;
                        encode_base64_std(&bytes)
                    };
                    let resp = client
                        .enqueue_torrent(&TorrentEnqueueRequest {
                            magnet_or_torrent_b64,
                            dest_dir: dest_dir.clone(),
                            selected_files: selected_files.clone(),
                            seed_ratio,
                            allow_lan_peers: false,
                            allow_private_network,
                        })
                        .await
                        .map_err(|e| e.to_string())?;
                    adjust_added(&client, &resp.id, parsed_bps, paused).await?;
                    if cli.json {
                        print_json(&resp)?;
                    } else {
                        println!("{}", resp.id);
                    }
                }
                if urls.is_empty() {
                    return Ok(());
                }
            }
            let mut parsed_headers = parse_headers(&headers)?;
            if let Some(request) = curl {
                urls.push(request.url);
                parsed_headers.extend(request.headers);
                filename = filename.or(request.output_filename);
            }
            if urls.is_empty() {
                return Err(
                    "provide at least one URL, `--curl -`, `--metalink`, or `--torrent`".to_owned(),
                );
            }
            let expanded_urls = expand_urls(urls)?;
            let parsed_proxy = proxy.as_deref().map(parse_proxy_spec).transpose()?;
            let parsed_checksum = checksum.as_deref().map(parse_checksum_spec).transpose()?;
            let scheme = SchemeOptions {
                allow_plaintext_ftp,
                s3_endpoint,
                s3_region,
            };

            let mut enqueued = Vec::new();
            for url in expanded_urls {
                let req = EnqueueRequest {
                    url,
                    referrer_url: referer.clone(),
                    source_title: None,
                    headers: parsed_headers.clone(),
                    dest_dir: dest_dir.clone(),
                    filename: filename.clone(),
                    priority_mode: priority.into(),
                    expected_checksum: parsed_checksum.clone(),
                    proxy: parsed_proxy.clone(),
                    max_conns,
                    max_bps: parsed_bps,
                    allow_private_network,
                    start_paused: paused,
                    tags: Vec::new(),
                    notes: None,
                    allowed_hosts: None,
                    idempotency_key: None,
                    scheme: scheme.clone(),
                };
                let resp = client.enqueue(&req).await.map_err(|e| e.to_string())?;
                enqueued.push(resp);
            }

            if wait && !paused {
                let mut completed_details = Vec::new();
                for item in &enqueued {
                    let detail =
                        wait_until_terminal(&client, &item.id, cli.quiet || cli.json).await?;
                    if detail.summary.state != DownloadState::Completed {
                        let msg = detail.error_message.unwrap_or_else(|| {
                            format!("ended in state {:?}", detail.summary.state)
                        });
                        return Err(format!("download `{}` failed: {msg}", item.id));
                    }
                    completed_details.push(detail);
                }
                if cli.json {
                    if completed_details.len() == 1 {
                        print_json(&completed_details[0])?;
                    } else {
                        print_json(&completed_details)?;
                    }
                } else {
                    for d in &completed_details {
                        if cli.quiet {
                            println!("{}", d.summary.id);
                        } else {
                            println!(
                                "completed {} -> {} ({} bytes, blake3={})",
                                d.summary.id,
                                clean(d.summary.final_path.as_deref().unwrap_or("-")),
                                d.summary.downloaded_bytes,
                                d.summary.computed_blake3.as_deref().unwrap_or("-")
                            );
                        }
                    }
                }
            } else if cli.json {
                if enqueued.len() == 1 {
                    print_json(&enqueued[0])?;
                } else {
                    print_json(&enqueued)?;
                }
            } else {
                for resp in &enqueued {
                    if cli.quiet {
                        println!("{}", resp.id);
                    } else {
                        println!("enqueued {} ({:?})", resp.id, resp.state);
                        if let Some(ref dup) = resp.dedup_warning {
                            eprintln!(
                                "warning: duplicate ({}) matches existing {} ({})",
                                dup.match_kind,
                                clean(&dup.existing_id),
                                clean(dup.final_path.as_deref().unwrap_or("-"))
                            );
                        }
                    }
                }
            }
            Ok(())
        }
        Commands::Pause { id, all } => {
            if all {
                let n = client.pause_all().await.map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&serde_json::json!({ "paused": n }))?;
                } else if !cli.quiet {
                    println!("paused {n} download(s)");
                }
                Ok(())
            } else if let Some(dl_id) = id {
                client.pause(&dl_id).await.map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&serde_json::json!({ "id": dl_id, "state": "Paused" }))?;
                } else if !cli.quiet {
                    println!("paused {dl_id}");
                }
                Ok(())
            } else {
                Err("specify `<ID>` or `--all`".to_owned())
            }
        }
        Commands::Resume {
            id,
            all,
            restart,
            seed_ratio,
        } => {
            if all {
                let n = client
                    .resume_all(restart)
                    .await
                    .map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&serde_json::json!({ "resumed": n }))?;
                } else if !cli.quiet {
                    println!("resumed {n} download(s)");
                }
                Ok(())
            } else if let Some(dl_id) = id {
                client
                    .resume(
                        &dl_id,
                        ResumeRequest {
                            restart_from_zero: restart,
                            seed_ratio,
                            ..ResumeRequest::default()
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&serde_json::json!({ "id": dl_id, "restarted": restart }))?;
                } else if !cli.quiet {
                    println!("resumed {dl_id}");
                }
                Ok(())
            } else {
                Err("specify `<ID>` or `--all`".to_owned())
            }
        }
        Commands::Move {
            id,
            first,
            last: _,
            before,
        } => {
            let place = match before {
                Some(other) => LinePlace::Before(other),
                None if first => LinePlace::First,
                None => LinePlace::Last,
            };
            let request = ResumeRequest {
                place: Some(place),
                ..ResumeRequest::default()
            };
            client
                .resume(&id, request)
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                let summary = client.get_download(&id).await.map_err(|e| e.to_string())?;
                print_json(&summary.summary)?;
            } else if !cli.quiet {
                println!("moved {id}");
            }
            Ok(())
        }
        Commands::Limit { id, rate } => {
            let bps = if rate.trim() == "0" {
                0
            } else {
                parse_rate_bps(&rate)?
            };
            let request = ResumeRequest {
                max_bps: Some(bps),
                ..ResumeRequest::default()
            };
            client
                .resume(&id, request)
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&serde_json::json!({ "id": id, "max_bps": (bps > 0).then_some(bps) }))?;
            } else if !cli.quiet && bps == 0 {
                println!("{id} has no limit of its own");
            } else if !cli.quiet {
                println!("{id} is limited to {bps} bytes per second");
            }
            Ok(())
        }
        Commands::Remove {
            ids,
            trash,
            delete_files,
        } => {
            for id in &ids {
                let removed = if trash {
                    client.trash_download(id).await
                } else {
                    client.delete_download(id, delete_files).await
                };
                removed.map_err(|e| format!("{id}: {e}"))?;
                if !cli.json && !cli.quiet {
                    println!("removed {id}");
                }
            }
            if cli.json {
                print_json(&serde_json::json!({ "removed": ids }))?;
            }
            Ok(())
        }
        Commands::Cancel { id, keep_partial } => {
            client
                .cancel(
                    &id,
                    CancelRequest {
                        delete_partial: !keep_partial,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&serde_json::json!({ "id": id, "state": "Cancelled" }))?;
            } else if !cli.quiet {
                println!("cancelled {id}");
            }
            Ok(())
        }
        Commands::Refresh {
            id,
            new_url,
            headers,
            referer,
        } => {
            let parsed_headers = parse_headers(&headers)?;
            let resp = client
                .refresh(
                    &id,
                    &RefreshRequest {
                        new_url,
                        referrer_url: referer,
                        headers: parsed_headers,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else if !cli.quiet {
                println!(
                    "refreshed {} (verified_by={:?}, state={:?})",
                    resp.id, resp.verified_by, resp.state
                );
            }
            Ok(())
        }
        Commands::Relink {
            id,
            new_path,
            skip_blake3,
        } => {
            let resp = client
                .relink(
                    &id,
                    &RelinkRequest {
                        new_path: new_path.to_string_lossy().into_owned(),
                        verify_blake3: !skip_blake3,
                        move_file: false,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else if !cli.quiet {
                println!(
                    "relinked {} -> {} ({:?})",
                    resp.id,
                    clean(&resp.final_path),
                    resp.file_presence
                );
            }
            Ok(())
        }
        #[cfg(feature = "tui")]
        Commands::Tui => {
            let origin = match cli.remote.as_deref() {
                Some(url) => dm_cli::tui::app::Origin::Remote(remote_host(url)),
                None => dm_cli::tui::app::Origin::Local,
            };
            dm_cli::tui::run(client, origin)
                .await
                .map_err(|e| e.to_string())
        }
        Commands::Remotes { action } => remotes::run(&client, action, cli.json).await,
        Commands::Handoff {
            id,
            remote,
            send_headers,
        } => remotes::handoff(&client, &id, &remote, send_headers, cli.json).await,
        #[cfg(feature = "mcp")]
        Commands::Mcp { .. } => unreachable!(),
        Commands::Why { id } => {
            let found = client.diagnose(&id).await.map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&found)?;
            } else {
                println!("{}", why::report(&found));
            }
            Ok(())
        }
        Commands::Peers { id } => {
            let peers = client
                .download_peers(&id)
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&peers)?;
            } else {
                print_peers(&peers);
            }
            Ok(())
        }
        Commands::Status { id, watch } => {
            if watch {
                let mut stream = client
                    .subscribe_events(Some(100))
                    .await
                    .map_err(|e| e.to_string())?;
                while let Some(evt) = stream.next_event().await.map_err(|e| e.to_string())? {
                    if cli.json {
                        print_json(&evt)?;
                    } else if !cli.quiet {
                        println!("{evt:?}");
                    }
                    if let Some(ref target) = id
                        && matches!(
                            evt,
                            DownloadEvent::Completed { ref id, .. }
                                | DownloadEvent::DownloadFailed { ref id, .. }
                                if id == target
                        )
                    {
                        break;
                    }
                }
                return Ok(());
            }

            if let Some(dl_id) = id {
                let detail = client
                    .get_download(&dl_id)
                    .await
                    .map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&detail)?;
                } else {
                    println!(
                        "{}  {:?}  {}/{} bytes  {}",
                        detail.summary.id,
                        detail.summary.state,
                        detail.summary.downloaded_bytes,
                        detail
                            .summary
                            .total_bytes
                            .map_or_else(|| "?".to_owned(), |v| v.to_string()),
                        clean(&detail.summary.filename)
                    );
                }
            } else {
                let health = client.health().await.map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&health)?;
                } else {
                    println!(
                        "downdeck-daemon v{} pid={} portable={} active={} uptime={}ms",
                        health.daemon_version,
                        health.pid,
                        health.portable,
                        health.active_downloads,
                        health.uptime_ms
                    );
                }
            }
            Ok(())
        }
        Commands::List {
            state,
            category,
            limit,
        } => {
            let state = state.as_deref().map(parse_cli_state).transpose()?;
            let filter = ListFilter {
                states: state.into_iter().collect(),
                category,
                ..ListFilter::default()
            };
            let resp = client
                .list_downloads(&filter, Some(limit), None)
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else {
                for item in &resp.items {
                    if cli.quiet {
                        println!("{}", item.id);
                    } else {
                        println!(
                            "{}  {:<10?}  {:<10?}  {}  {}",
                            item.id,
                            item.state,
                            item.file_presence,
                            item.downloaded_bytes,
                            clean(&item.filename)
                        );
                    }
                }
            }
            Ok(())
        }
        Commands::Search {
            query,
            presence,
            limit,
        } => {
            let resp = client
                .search_history(&query, presence.map(Into::into), Some(limit), Some(0))
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else {
                for item in &resp.items {
                    if cli.quiet {
                        println!("{}", item.id);
                    } else {
                        println!(
                            "{}  {:<10?}  {}  ({})",
                            item.id,
                            item.file_presence,
                            clean(&item.filename),
                            clean(item.final_path.as_deref().unwrap_or("-"))
                        );
                    }
                }
            }
            Ok(())
        }
        Commands::Inspect { id } => {
            let detail = client.get_download(&id).await.map_err(|e| e.to_string())?;
            print_json(&detail)?;
            Ok(())
        }
        Commands::SigningKey { action } => signing_keys::run(&client, action, cli.json).await,
        #[cfg(feature = "receipt")]
        Commands::Receipt { action } => match action {
            receipt::ReceiptAction::Export { id, out_path } => {
                receipt::export(&client, &id, &out_path, cli.json).await
            }
            // Handled above, without a daemon.
            receipt::ReceiptAction::Verify { .. } => unreachable!(),
        },
        Commands::Verify {
            id,
            expected,
            signature,
            minisig,
        } => {
            let (algo, expected_hex) = match expected.as_deref() {
                Some(spec) => {
                    let parsed = parse_checksum_spec(spec)?;
                    (Some(parsed.algo), Some(parsed.hex))
                }
                None => (None, None),
            };
            // The daemon has another working folder.
            let signature_path = minisig
                .as_deref()
                .map(std::path::absolute)
                .transpose()
                .map_err(|e| format!("invalid --minisig path: {e}"))?
                .map(|p| p.to_string_lossy().into_owned());
            let resp = client
                .verify(
                    &id,
                    &VerifyRequest {
                        algo,
                        expected_hex,
                        check_signature: signature || minisig.is_some(),
                        signature_path,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else if !cli.quiet {
                println!(
                    "verify {}: matched={} ({:?}={})",
                    id, resp.matched, resp.algo, resp.computed_hex
                );
                if let Some(view) = &resp.signature {
                    println!("signature: {}", signing_keys::describe(view));
                }
            }
            if resp
                .signature
                .as_ref()
                .is_some_and(|s| s.status != SignatureStatus::Verified)
            {
                return Err(format!("the signature of `{id}` was not verified"));
            }
            if !resp.matched {
                return Err(format!("checksum mismatch for `{id}`"));
            }
            Ok(())
        }
        Commands::Plugin { action } => run_plugin_command(&client, action, cli.json).await,
        Commands::Sidecar { action } => run_sidecar_command(&client, action, cli.json).await,
        Commands::Remote { action } => match action {
            RemoteAction::Key { action } => match action {
                RemoteKeyAction::Create { label, scope } => {
                    let scope = RemoteScope::parse(&scope).ok_or_else(|| {
                        format!("invalid scope `{scope}` (expected read|control|admin)")
                    })?;
                    let created = client
                        .remote_key_create(&RemoteKeyCreateRequest { label, scope })
                        .await
                        .map_err(|e| e.to_string())?;
                    if cli.json {
                        return print_json(&created);
                    }
                    println!("id:    {}", created.id8);
                    println!("label: {}", created.label);
                    println!("scope: {}", created.scope.as_str());
                    println!("key:   {}", created.key.expose_secret());
                    eprintln!(
                        "Store this key now: it is shown exactly once and cannot be recovered."
                    );
                    Ok(())
                }
                RemoteKeyAction::List => {
                    let list = client.remote_key_list().await.map_err(|e| e.to_string())?;
                    if cli.json {
                        return print_json(&list);
                    }
                    if list.items.is_empty() {
                        println!("no remote keys");
                    }
                    for k in &list.items {
                        let state = if k.revoked_at.is_some() {
                            "revoked"
                        } else {
                            "active"
                        };
                        println!(
                            "{}  {:<8} {:<7} {}  created={} last_used={}",
                            k.id8,
                            k.scope.as_str(),
                            state,
                            k.label,
                            k.created_at,
                            k.last_used_at
                                .map_or_else(|| "never".to_owned(), |t| t.to_string()),
                        );
                    }
                    Ok(())
                }
                RemoteKeyAction::Revoke { id8 } => {
                    client
                        .remote_key_revoke(&id8)
                        .await
                        .map_err(|e| e.to_string())?;
                    println!("revoked remote key {id8}");
                    Ok(())
                }
            },
            #[cfg(feature = "remote")]
            RemoteAction::Cert { .. } => unreachable!(),
        },
        Commands::Daemon { .. } | Commands::NativeHost { .. } => unreachable!(),
        Commands::Sftp { action } => match action {
            SftpAction::ApproveHostKey {
                host,
                port,
                key_openssh,
            } => {
                let resp = client
                    .approve_sftp_host_key(&SftpApproveHostKeyRequest {
                        host,
                        port,
                        key_openssh,
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&resp)?;
                } else {
                    println!(
                        "pinned {}:{} ({})",
                        resp.host, resp.port, resp.sha256_fingerprint
                    );
                }
                Ok(())
            }
        },
        Commands::Net { action } => match action {
            NetAction::Interfaces => {
                let ifaces = client
                    .list_network_interfaces()
                    .await
                    .map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&ifaces)?;
                } else {
                    for i in ifaces {
                        let status = if i.is_up { "UP" } else { "DOWN" };
                        println!(
                            "{} [{}] idx={} v6={} {} ips={}",
                            i.friendly_name,
                            i.name,
                            i.index,
                            i.ipv6_index,
                            status,
                            i.ips.join(",")
                        );
                    }
                }
                Ok(())
            }
            NetAction::Status => {
                let s = client
                    .get_network_settings()
                    .await
                    .map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&s)?;
                } else {
                    println!(
                        "dns_mode={:?} bind_interface={} vpn_kill_switch={} dht={} proxy={}",
                        s.dns_mode,
                        s.bind_interface.as_deref().unwrap_or("(default)"),
                        s.vpn_kill_switch,
                        if s.no_dht { "off" } else { "on" },
                        s.proxy.map_or_else(
                            || "(none)".to_owned(),
                            |p| format!("{}:{}", p.host, p.port)
                        )
                    );
                }
                Ok(())
            }
            NetAction::SetDoh {
                mode,
                endpoint,
                bootstrap_ips,
            } => {
                let mut cur = client
                    .get_network_settings()
                    .await
                    .map_err(|e| e.to_string())?;
                cur.dns_mode = match mode.to_ascii_lowercase().as_str() {
                    "system" => DnsModeDto::System,
                    "cloudflare" => DnsModeDto::Cloudflare,
                    "quad9" => DnsModeDto::Quad9,
                    "custom" => DnsModeDto::Custom,
                    other => {
                        return Err(format!(
                            "invalid DNS mode `{other}` (expected system|cloudflare|quad9|custom)"
                        ));
                    }
                };
                cur.doh_endpoint = endpoint;
                cur.doh_bootstrap_ips = bootstrap_ips;
                let updated = client
                    .update_network_settings(&cur)
                    .await
                    .map_err(|e| e.to_string())?;
                print_json(&updated)
            }
            NetAction::SetNic { interface } => {
                let mut cur = client
                    .get_network_settings()
                    .await
                    .map_err(|e| e.to_string())?;
                cur.bind_interface = if interface.eq_ignore_ascii_case("clear") {
                    None
                } else {
                    Some(interface)
                };
                let updated = client
                    .update_network_settings(&cur)
                    .await
                    .map_err(|e| e.to_string())?;
                print_json(&updated)
            }
            NetAction::SetProxy { address } => {
                let mut cur = client
                    .get_network_settings()
                    .await
                    .map_err(|e| e.to_string())?;
                cur.proxy = if address.eq_ignore_ascii_case("clear") {
                    None
                } else {
                    let proxy = parse_proxy_spec(&address)?;
                    if proxy.password.is_some() {
                        return Err(
                            "leave the password out and store it with `downdeck vault set proxy_password --stdin`"
                                .to_owned(),
                        );
                    }
                    Some(ProxySettingsDto {
                        scheme: proxy.scheme,
                        host: proxy.host,
                        port: proxy.port,
                        username: proxy.username,
                    })
                };
                let updated = client
                    .update_network_settings(&cur)
                    .await
                    .map_err(|e| e.to_string())?;
                print_json(&updated)
            }
            NetAction::Dht { state } => {
                let mut cur = client
                    .get_network_settings()
                    .await
                    .map_err(|e| e.to_string())?;
                cur.no_dht = !parse_on_off("DHT", &state)?;
                let updated = client
                    .update_network_settings(&cur)
                    .await
                    .map_err(|e| e.to_string())?;
                print_json(&updated)
            }
            NetAction::KillSwitch { state } => {
                let mut cur = client
                    .get_network_settings()
                    .await
                    .map_err(|e| e.to_string())?;
                cur.vpn_kill_switch = parse_on_off("kill-switch", &state)?;
                let updated = client
                    .update_network_settings(&cur)
                    .await
                    .map_err(|e| e.to_string())?;
                print_json(&updated)
            }
        },
        Commands::Vault { action } => match action {
            VaultAction::Set {
                kind,
                label,
                stdin,
                env,
            } => {
                let secret = if stdin {
                    let mut buf = String::new();
                    io::stdin()
                        .read_line(&mut buf)
                        .map_err(|e| format!("failed reading secret from stdin: {e}"))?;
                    buf.trim_end_matches(['\r', '\n']).to_owned()
                } else if let Some(var) = env {
                    std::env::var(&var)
                        .map_err(|_| format!("environment variable `{var}` is not set"))?
                } else {
                    return Err(
                        "specify `--stdin` or `--env <VAR>` (never pass secrets as CLI args!)"
                            .to_owned(),
                    );
                };
                if secret.is_empty() {
                    return Err("refusing to store empty secret".to_owned());
                }
                client
                    .vault_set(
                        &kind,
                        &VaultWriteRequest {
                            secret: Redacted::new(secret),
                            label,
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                println!("stored `{kind}` in write-only vault");
                Ok(())
            }
            VaultAction::Delete { kind, label } => {
                client
                    .vault_delete(&kind, label.as_deref())
                    .await
                    .map_err(|e| e.to_string())?;
                println!("deleted `{kind}` from vault");
                Ok(())
            }
        },
    }
}

fn print_install_plan(
    plan: &dm_native_host::register::RegistrationPlan,
    yes: bool,
    dry_run: bool,
    json_out: bool,
) -> Result<(), String> {
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(plan).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    println!("Plan mode: {:?}", plan.mode);
    println!("Host target: {}", plan.host_target_path);
    for a in &plan.actions {
        println!("  - {a:?}");
    }
    for w in &plan.replaces_existing {
        println!("  ! Replaces existing: {w}");
    }
    for f in &plan.skipped_foreign {
        println!("  ! Skipped foreign: {f}");
    }
    for s in &plan.unsupported_sandboxes {
        println!("  ! Unsupported sandbox: {s}");
    }
    if !yes || dry_run {
        println!("(No changes made. Re-run with `--yes` to apply this plan.)");
    }
    Ok(())
}

fn print_uninstall_plan(
    actions: &[dm_native_host::register::PlanAction],
    skipped: &[String],
    yes: bool,
    dry_run: bool,
    json_out: bool,
) -> Result<(), String> {
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "applied": yes && !dry_run,
                "actions": actions,
                "skipped_foreign": skipped,
            }))
            .map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    for a in actions {
        println!("  - {a:?}");
    }
    for f in skipped {
        println!("  ! Preserved foreign: {f}");
    }
    if !yes || dry_run {
        println!("(No changes made. Re-run with `--yes` to remove these entries.)");
    }
    Ok(())
}

fn handle_native_host_cmd(
    action: NativeHostAction,
    dirs: &AppDirs,
    json_out: bool,
) -> Result<(), String> {
    use dm_native_host::register::{
        BrowserKind, InstallOptions, RegistrationMode, SystemRegistry, apply_install,
        apply_uninstall, current_home_dir, daemon_binary_name, host_binary_name, inspect_status,
        plan_install, plan_uninstall,
    };

    let home = current_home_dir().ok_or_else(|| "cannot resolve user home directory".to_owned())?;
    let reg = SystemRegistry;
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let mode = match &dirs.mode {
        AppMode::Portable(root) => RegistrationMode::Portable(root.clone()),
        AppMode::Standard => RegistrationMode::Standard,
    };

    match action {
        NativeHostAction::Status {
            browser,
            manifest_dir,
        } => {
            let browsers = BrowserKind::parse_list(&browser).map_err(|e| e.to_string())?;
            let rows = inspect_status(&browsers, &home, manifest_dir.as_deref(), &reg);
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
                );
            } else {
                for r in rows {
                    println!("{}: {:?}", r.browser.as_str(), r.status);
                }
            }
            Ok(())
        }
        NativeHostAction::Install {
            browser,
            manifest_dir,
            extension_ids,
            dry_run,
            yes,
            force_replace,
        } => {
            let browsers = BrowserKind::parse_list(&browser).map_err(|e| e.to_string())?;
            let opts = InstallOptions {
                browsers,
                mode,
                host_source_exe: exe_dir.join(host_binary_name()),
                daemon_exe: exe_dir.join(daemon_binary_name()),
                manifest_dir_override: manifest_dir,
                extra_extension_ids: extension_ids,
                force_replace_foreign: force_replace,
            };
            let plan = if dry_run || !yes {
                plan_install(&opts, &home, &reg).map_err(|e| e.to_string())?
            } else {
                apply_install(&opts, &home, &reg).map_err(|e| e.to_string())?
            };
            print_install_plan(&plan, yes, dry_run, json_out)
        }
        NativeHostAction::Uninstall {
            browser,
            manifest_dir,
            dry_run,
            yes,
        } => {
            let browsers = BrowserKind::parse_list(&browser).map_err(|e| e.to_string())?;
            let (actions, skipped) = if dry_run || !yes {
                plan_uninstall(&browsers, &home, manifest_dir.as_deref(), &reg)
            } else {
                apply_uninstall(&browsers, &home, manifest_dir.as_deref(), &reg)
                    .map_err(|e| e.to_string())?
            };
            print_uninstall_plan(&actions, &skipped, yes, dry_run, json_out)
        }
    }
}

async fn handle_daemon_cmd(
    action: DaemonAction,
    dirs: &AppDirs,
    json: bool,
    quiet: bool,
) -> Result<(), String> {
    match action {
        DaemonAction::Start { foreground } => {
            if let Ok(client) = IpcClient::from_app_dirs(dirs)
                && let Ok(health) = client.health().await
            {
                if json {
                    print_json(&health)?;
                } else if !quiet {
                    println!("downdeck-daemon already running (pid={})", health.pid);
                }
                return Ok(());
            }

            if foreground {
                let mut cmd = build_daemon_command(dirs, true)?;
                let status = cmd
                    .status()
                    .map_err(|e| format!("failed launching downdeck-daemon: {e}"))?;
                if !status.success() {
                    return Err(format!("downdeck-daemon exited with {status}"));
                }
                Ok(())
            } else {
                let client = connect_or_autostart(dirs, true).await?;
                let health = client.health().await.map_err(|e| e.to_string())?;
                if json {
                    print_json(&health)?;
                } else if !quiet {
                    println!("started downdeck-daemon (pid={})", health.pid);
                }
                Ok(())
            }
        }
        DaemonAction::Stop => {
            let client = IpcClient::from_app_dirs(dirs).map_err(|e| e.to_string())?;
            client
                .shutdown(ShutdownRequest::default())
                .await
                .map_err(|e| e.to_string())?;
            // Wait briefly for daemon to finish draining, truncating SQLite WAL, and unlinking its token.
            let token_path = dirs.token_path();
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if !token_path.exists() && client.health().await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if json {
                print_json(&serde_json::json!({ "stopped": true }))?;
            } else if !quiet {
                println!("downdeck-daemon stopped");
            }
            Ok(())
        }
        DaemonAction::Status => {
            let client = IpcClient::from_app_dirs(dirs).map_err(|e| e.to_string())?;
            let health = client.health().await.map_err(|e| e.to_string())?;
            if json {
                print_json(&health)?;
            } else if !quiet {
                println!(
                    "running pid={} version={} portable={} active={}",
                    health.pid, health.daemon_version, health.portable, health.active_downloads
                );
            }
            Ok(())
        }
    }
}

async fn connect_or_autostart(dirs: &AppDirs, allow_autostart: bool) -> Result<IpcClient, String> {
    if let Ok(client) = IpcClient::from_app_dirs(dirs)
        && client.health().await.is_ok()
    {
        return Ok(client);
    }

    if !allow_autostart {
        return Err("downdeck-daemon is not running (re-run without `--no-autostart` or run `downdeck daemon start`)".to_owned());
    }

    let (daemon_exe, daemon_args) = build_daemon_invocation(dirs, false)?;
    dm_platform::spawn_detached_background(&daemon_exe, &daemon_args)
        .map_err(|e| format!("failed auto-spawning downdeck-daemon: {e}"))?;

    // Retry `/v1/health` with bounded backoff up to `3 s`.
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut delay_ms: u64 = 25;
    let mut last_err: Option<IpcError> = None;

    while Instant::now() < deadline {
        if let Ok(client) = IpcClient::from_app_dirs(dirs) {
            match client.health().await {
                Ok(_) => return Ok(client),
                Err(err) => last_err = Some(err),
            }
        }
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        delay_ms = (delay_ms * 2).min(200);
    }

    Err(format!(
        "timed out waiting 3s for downdeck-daemon startup{}",
        last_err.map_or_else(String::new, |e| format!(": {e}"))
    ))
}

fn build_daemon_command(dirs: &AppDirs, foreground: bool) -> Result<Command, String> {
    let (daemon_exe, args) = build_daemon_invocation(dirs, foreground)?;
    let mut cmd = Command::new(daemon_exe);
    cmd.args(args);
    Ok(cmd)
}

fn build_daemon_invocation(
    dirs: &AppDirs,
    foreground: bool,
) -> Result<(PathBuf, Vec<OsString>), String> {
    let daemon_exe = resolve_daemon_binary_path()?;
    let mut args: Vec<OsString> = Vec::new();
    if let AppMode::Portable(ref root) = dirs.mode {
        args.push(OsString::from("--portable"));
        args.push(root.as_os_str().to_os_string());
    }
    if foreground {
        args.push(OsString::from("--foreground"));
    }
    Ok((daemon_exe, args))
}

fn resolve_daemon_binary_path() -> Result<PathBuf, String> {
    if let Ok(override_path) = std::env::var("DOWNDECK_DAEMON_BIN") {
        return Ok(PathBuf::from(override_path));
    }
    let current = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let bin_name = if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    };
    if let Some(parent) = current.parent() {
        let sibling = parent.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
        // When running from `target/debug/deps/` during integration tests, check parent dir too.
        if let Some(grandparent) = parent.parent() {
            let parent_sibling = grandparent.join(bin_name);
            if parent_sibling.is_file() {
                return Ok(parent_sibling);
            }
        }
    }
    Ok(Path::new(bin_name).to_path_buf())
}

fn stream_inspect_request(source: StreamSource) -> Result<StreamInspectRequest, String> {
    Ok(StreamInspectRequest {
        url: source.url,
        referrer_url: source.referer,
        headers: parse_headers(&source.headers)?,
        proxy: source.proxy.as_deref().map(parse_proxy_spec).transpose()?,
        allow_private_network: source.allow_private_network,
    })
}

/// The choices a stream offers. Every text from the stream is stripped of terminal controls.
fn stream_report(found: &StreamInspectResponse) -> String {
    if !found.supported {
        return format!(
            "cannot be saved: {}",
            clean(found.reason.as_deref().unwrap_or("unsupported stream"))
        );
    }
    let kind = match found.kind {
        Some(StreamKind::Hls) => "HLS",
        Some(StreamKind::Dash) => "DASH",
        None => "stream",
    };
    let seconds = found.duration_ms.unwrap_or(0) / 1000;
    let mut out = format!(
        "{kind}, {}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if let Some(bytes) = found.estimated_bytes {
        let _ = write!(out, ", about {} MB", bytes.div_ceil(1_000_000));
    }
    for v in &found.variants {
        let size = match (v.width, v.height) {
            (Some(w), Some(h)) => format!("{w}x{h}"),
            _ => "-".to_owned(),
        };
        let _ = write!(
            out,
            "\n  video {}  {size}  {} kb/s  {}{}",
            v.id,
            v.bandwidth.unwrap_or(0) / 1000,
            clean(v.codecs.as_deref().unwrap_or("")),
            if v.supported { "" } else { "  (unsupported)" }
        );
    }
    for a in &found.audio {
        let _ = write!(
            out,
            "\n  audio {}  {}  {}{}",
            a.id,
            clean(&a.name),
            clean(a.language.as_deref().unwrap_or("")),
            if a.default { "  (default)" } else { "" }
        );
    }
    out
}

async fn wait_until_terminal(
    client: &IpcClient,
    id: &str,
    quiet: bool,
) -> Result<dm_protocol::v1::DownloadDetail, String> {
    loop {
        let detail = client.get_download(id).await.map_err(|e| e.to_string())?;
        if matches!(
            detail.summary.state,
            DownloadState::Completed
                | DownloadState::Failed
                | DownloadState::Cancelled
                | DownloadState::AwaitingRefresh
        ) {
            if !quiet {
                let _ = io::stderr().flush();
            }
            return Ok(detail);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn expand_urls(raw: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for item in raw {
        if item == "-" {
            let stdin = io::stdin();
            for line in stdin.lock().lines() {
                let l = line.map_err(|e| format!("failed reading stdin URLs: {e}"))?;
                let trimmed = l.trim();
                if !trimmed.is_empty() && !trimmed.starts_with('#') {
                    out.push(trimmed.to_owned());
                }
            }
        } else {
            out.push(item);
        }
    }
    if out.is_empty() {
        return Err("no URLs supplied".to_owned());
    }
    Ok(out)
}

fn parse_headers(raw: &[String]) -> Result<BTreeMap<String, Redacted<String>>, String> {
    let mut map = BTreeMap::new();
    for entry in raw {
        let (k, v) = entry
            .split_once(':')
            .ok_or_else(|| format!("invalid header `{entry}` (expected `Key: Value`)"))?;
        let key = k.trim();
        if key.is_empty() {
            return Err(format!("empty header name in `{entry}`"));
        }
        map.insert(key.to_owned(), Redacted::new(v.trim().to_owned()));
    }
    Ok(map)
}

fn parse_proxy_spec(raw: &str) -> Result<ProxySpec, String> {
    let parsed = url::Url::parse(raw).map_err(|e| format!("invalid proxy URL `{raw}`: {e}"))?;
    let scheme = match parsed.scheme() {
        "http" => ProxyScheme::Http,
        "https" => ProxyScheme::Https,
        "socks5" => ProxyScheme::Socks5,
        "socks5h" => ProxyScheme::Socks5h,
        other => {
            return Err(format!(
                "unsupported proxy scheme `{other}` (use http/https/socks5/socks5h)"
            ));
        }
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("proxy URL `{raw}` missing host"))?
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(match scheme {
        ProxyScheme::Http => 8080,
        ProxyScheme::Https => 443,
        ProxyScheme::Socks5 | ProxyScheme::Socks5h => 1080,
    });
    let username = if parsed.username().is_empty() {
        None
    } else {
        Some(parsed.username().to_owned())
    };
    let password = parsed.password().map(|p| Redacted::new(p.to_owned()));

    Ok(ProxySpec {
        scheme,
        host,
        port,
        username,
        password,
    })
}

fn parse_checksum_spec(raw: &str) -> Result<ChecksumSpec, String> {
    let (algo_str, hex) = raw
        .split_once(':')
        .ok_or_else(|| format!("invalid checksum `{raw}` (expected `algo:hex`)"))?;
    let algo = match algo_str.trim().to_ascii_lowercase().as_str() {
        "blake3" => ChecksumAlgo::Blake3,
        "sha256" | "sha-256" => ChecksumAlgo::Sha256,
        "sha512" | "sha-512" => ChecksumAlgo::Sha512,
        "md5" => ChecksumAlgo::Md5,
        other => return Err(format!("unsupported checksum algorithm `{other}`")),
    };
    let hex_clean = hex.trim();
    if hex_clean.is_empty() || !hex_clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid hex digest in checksum `{raw}`"));
    }
    Ok(ChecksumSpec {
        algo,
        hex: hex_clean.to_ascii_lowercase(),
    })
}

fn parse_on_off(what: &str, state: &str) -> Result<bool, String> {
    match state.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        other => Err(format!("invalid {what} state `{other}` (expected on|off)")),
    }
}

fn is_magnet(link: &str) -> bool {
    link.get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("magnet:"))
}

/// What the requests for torrents and Metalink files cannot say themselves.
async fn adjust_added(
    client: &IpcClient,
    id: &str,
    max_bps: Option<u64>,
    paused: bool,
) -> Result<(), String> {
    if paused {
        client.pause(id).await.map_err(|e| e.to_string())?;
    }
    if max_bps.is_some() {
        let request = ResumeRequest {
            max_bps,
            ..ResumeRequest::default()
        };
        client
            .resume(id, request)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn parse_rate_bps(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    let (num_str, mult) = if let Some(n) = trimmed.strip_suffix(['G', 'g']) {
        (n, 1_000_000_000u64)
    } else if let Some(n) = trimmed.strip_suffix(['M', 'm']) {
        (n, 1_000_000u64)
    } else if let Some(n) = trimmed.strip_suffix(['K', 'k']) {
        (n, 1_000u64)
    } else {
        (trimmed, 1u64)
    };
    let base: u64 = num_str
        .trim()
        .parse()
        .map_err(|_| format!("invalid rate `{raw}`"))?;
    Ok(base.saturating_mul(mult))
}

fn parse_cli_state(raw: &str) -> Result<DownloadState, String> {
    match raw.to_ascii_lowercase().as_str() {
        "queued" => Ok(DownloadState::Queued),
        "probing" => Ok(DownloadState::Probing),
        "running" => Ok(DownloadState::Running),
        "paused" => Ok(DownloadState::Paused),
        "awaitingrefresh" | "awaiting_refresh" => Ok(DownloadState::AwaitingRefresh),
        "verifying" => Ok(DownloadState::Verifying),
        "finalizing" => Ok(DownloadState::Finalizing),
        "completed" => Ok(DownloadState::Completed),
        "failed" => Ok(DownloadState::Failed),
        "cancelled" | "canceled" => Ok(DownloadState::Cancelled),
        other => Err(format!("unknown download state `{other}`")),
    }
}

fn encode_base64_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// `downdeck sidecar …`: the daemon checks, downloads and verifies; this only asks and prints.
async fn run_sidecar_command(
    client: &IpcClient,
    action: SidecarAction,
    json: bool,
) -> Result<(), String> {
    let status = match action {
        SidecarAction::CheckUpdate { name } => {
            let found = client
                .check_sidecar_update(&name)
                .await
                .map_err(|e| e.to_string())?;
            if json {
                return print_json(&found);
            }
            println!("{}", sidecar_update_report(&name, &found));
            return Ok(());
        }
        SidecarAction::Update { name, yes } => {
            let found = client
                .check_sidecar_update(&name)
                .await
                .map_err(|e| e.to_string())?;
            if !yes || !found.update_available {
                if json {
                    return print_json(&found);
                }
                println!("{}", sidecar_update_report(&name, &found));
                if found.update_available {
                    println!("(No changes made. Re-run with `--yes` to approve and install.)");
                }
                return Ok(());
            }
            if !json {
                println!("{}", sidecar_update_report(&name, &found));
            }
            // Exactly the version that was just shown, not whatever is newest by now.
            client
                .install_sidecar(
                    &name,
                    &SidecarInstallRequest {
                        variant: "upstream".to_owned(),
                        license_accepted: true,
                        binary_url: None,
                        checksums_url: None,
                        asset_name: None,
                        version: Some(found.latest),
                    },
                )
                .await
        }
        SidecarAction::Rollback { name } => client.rollback_sidecar(&name).await,
    }
    .map_err(|e| e.to_string())?;
    if json {
        return print_json(&status);
    }
    println!(
        "{} is now at version {}.",
        clean(&status.name),
        clean(status.version.as_deref().unwrap_or("unknown"))
    );
    Ok(())
}

fn sidecar_update_report(name: &str, found: &SidecarUpdateDto) -> String {
    let installed = found.installed.as_deref().unwrap_or("not installed");
    let (name, installed, latest) = (clean(name), clean(installed), clean(&found.latest));
    if found.update_available {
        format!(
            "{name}: {installed} -> {latest} ({} bytes to download)",
            found.download_bytes
        )
    } else {
        format!("{name}: {installed} is up to date")
    }
}

/// `downdeck plugin …`. Every daemon-supplied string goes through the terminal sanitizer.
async fn run_plugin_command(
    client: &IpcClient,
    action: PluginAction,
    json: bool,
) -> Result<(), String> {
    match action {
        PluginAction::List => {
            let list = client.plugin_list().await.map_err(|e| e.to_string())?;
            if json {
                return print_json(&list);
            }
            if list.items.is_empty() {
                println!("No plugins installed.");
            }
            for p in &list.items {
                println!(
                    "{}  {}  {}  {}  integrity={}",
                    clean(&p.id),
                    clean(&p.version),
                    if p.enabled { "enabled" } else { "disabled" },
                    clean(&p.signature_status),
                    clean(&p.integrity),
                );
            }
            Ok(())
        }
        PluginAction::Install {
            dir,
            allow_unsigned,
            yes,
        } => install_plugin(client, &dir, allow_unsigned, yes, json).await,
        PluginAction::Extract { id, url } => {
            let result = client
                .plugin_extract(&id, &url)
                .await
                .map_err(|e| e.to_string())?;
            if json {
                return print_json(&result);
            }
            // Plugin output is untrusted: sanitize every line before it reaches the terminal.
            let text = serde_json::to_string_pretty(&result.output).map_err(|e| e.to_string())?;
            for line in text.lines() {
                println!("{}", clean(line));
            }
            Ok(())
        }
        PluginAction::Enable { id } => set_plugin_enabled(client, &id, true, json).await,
        PluginAction::Disable { id } => set_plugin_enabled(client, &id, false, json).await,
        PluginAction::Remove { id } => {
            client.plugin_remove(&id).await.map_err(|e| e.to_string())?;
            if !json {
                println!("Removed {}.", clean(&id));
            }
            Ok(())
        }
        PluginAction::Verify { id } => {
            let list = client.plugin_list().await.map_err(|e| e.to_string())?;
            let p = list
                .items
                .into_iter()
                .find(|p| p.id == id)
                .ok_or_else(|| "plugin not found".to_owned())?;
            if json {
                print_json(&p)?;
            } else {
                println!(
                    "{} {}: integrity={} signature={}",
                    clean(&p.id),
                    clean(&p.version),
                    clean(&p.integrity),
                    clean(&p.signature_status)
                );
            }
            if p.integrity == "ok" {
                Ok(())
            } else {
                Err(format!(
                    "plugin failed verification: {}",
                    clean(&p.integrity)
                ))
            }
        }
    }
}

/// Preview a plugin package, then install exactly the previewed module when `yes` is set.
async fn install_plugin(
    client: &IpcClient,
    dir: &std::path::Path,
    allow_unsigned: bool,
    yes: bool,
    json: bool,
) -> Result<(), String> {
    let dir =
        std::fs::canonicalize(dir).map_err(|e| format!("cannot open plugin directory: {e}"))?;
    let mut req = PluginInstallRequest {
        dir: dir.to_string_lossy().into_owned(),
        allow_unsigned,
        approve_sha256: None,
    };
    let preview = client
        .plugin_install(&req)
        .await
        .map_err(|e| e.to_string())?;
    if !json {
        print_plugin_preview(&preview);
    }
    if !yes {
        if json {
            return print_json(&preview);
        }
        println!("(No changes made. Re-run with `--yes` to approve and install.)");
        return Ok(());
    }
    // Approve exactly the hash that was just shown; the daemon re-verifies the package.
    req.approve_sha256 = Some(preview.plugin.wasm_sha256.clone());
    let done = client
        .plugin_install(&req)
        .await
        .map_err(|e| e.to_string())?;
    if json {
        return print_json(&done);
    }
    println!(
        "Installed {} {}.",
        clean(&done.plugin.id),
        clean(&done.plugin.version)
    );
    Ok(())
}

async fn set_plugin_enabled(
    client: &IpcClient,
    id: &str,
    enabled: bool,
    json: bool,
) -> Result<(), String> {
    let p = client
        .plugin_set_enabled(id, enabled)
        .await
        .map_err(|e| e.to_string())?;
    if json {
        return print_json(&p);
    }
    println!(
        "{} is now {}.",
        clean(&p.id),
        if p.enabled { "enabled" } else { "disabled" }
    );
    Ok(())
}

fn print_plugin_preview(r: &PluginInstallResponse) {
    let p = &r.plugin;
    println!("Plugin:      {} {}", clean(&p.id), clean(&p.version));
    println!("Name:        {}", clean(&p.name));
    println!("Author:      {}", clean(&p.author));
    println!("Description: {}", clean(&p.description));
    println!(
        "Hooks:       {}",
        p.hooks
            .iter()
            .map(|h| clean(h))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if p.capabilities.http_get_hosts.is_empty() {
        println!("Network:     none");
    } else {
        for h in &p.capabilities.http_get_hosts {
            println!("Network:     may GET from {}", clean(h));
        }
    }
    if p.capabilities.read_completed_metadata {
        println!("Metadata:    may read completed-download metadata");
    }
    println!("SHA-256:     {}", clean(&p.wasm_sha256));
    println!("Size:        {} bytes", r.wasm_bytes);
    match &p.signer_fingerprint {
        Some(fp) => println!("Signature:   verified, signer {}", clean(fp)),
        None => println!("Signature:   UNSIGNED (nothing proves who wrote this code)"),
    }
    if let Some(old) = &r.upgrade_from {
        println!("Replaces:    version {}", clean(old));
    }
}

fn print_json<T: serde::Serialize>(val: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(val).map_err(|e| e.to_string())?;
    println!("{}", escape_terminal_controls(&text));
    Ok(())
}

/// `serde_json` leaves `DEL`, C1 and bidi characters raw inside strings. Writes them as `\uXXXX`,
/// which parses back to the same value and cannot drive the terminal.
fn escape_terminal_controls(json: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c != '\n' && (c.is_control() || dm_cli::tui::sanitize::is_bidi_control(c)) {
            // Writing into a `String` cannot fail.
            let _ = write!(out, "\\u{:04x}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod json_escape_tests {
    use super::escape_terminal_controls;

    #[test]
    fn json_output_carries_no_terminal_controls_and_keeps_its_value() {
        let value = serde_json::json!({ "name": "a\u{9b}31mb\u{202e}c\u{7f}d\u{1b}]0;x" });
        let text = serde_json::to_string_pretty(&value).unwrap();
        let safe = escape_terminal_controls(&text);
        assert!(
            safe.chars()
                .all(|c| c == '\n' || !(c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c)))
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&safe).unwrap(),
            value
        );
    }
}
