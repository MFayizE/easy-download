#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use dm_daemon::log_file::LogFile;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::ShutdownRequest;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::writer::MakeWriterExt as _;

#[derive(Debug, Parser)]
#[command(
    name = "downdeck-daemon",
    version,
    about = "Headless download engine daemon for Downdeck"
)]
#[allow(clippy::struct_excessive_bools)] // independent CLI switches
struct DaemonCli {
    /// Force portable mode rooted at `<DIR>` (`<DIR>/data/{db,config,logs,run}`).
    #[arg(long, value_name = "DIR")]
    portable: Option<PathBuf>,

    /// Run in foreground (for systemd, Docker, or debugging).
    #[arg(long)]
    foreground: bool,

    /// Ask the running daemon of the same data folder to end, wait for it, and exit.
    #[arg(long)]
    stop: bool,

    /// Override default download destination directory.
    #[arg(long, value_name = "DIR")]
    dest_dir: Option<PathBuf>,

    /// Opt-in authenticated remote listener address (TLS required unless a proxy / override flag is set).
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "ADDR")]
    listen_remote: Option<std::net::SocketAddr>,

    /// PEM certificate chain for `--listen-remote` (requires `--tls-key`).
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "PEM")]
    tls_cert: Option<PathBuf>,

    /// PEM private key for `--listen-remote` (must be readable only by the current user).
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "PEM")]
    tls_key: Option<PathBuf>,

    /// Exact public origin (`https://host[:port]`, no path) enabling browser cookie login.
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "URL")]
    public_origin: Option<String>,

    /// Trust `X-Forwarded-*` from `--trusted-proxy-cidrs` (TLS-terminating reverse proxy).
    #[cfg(feature = "remote")]
    #[arg(long)]
    trust_proxy: bool,

    /// Comma-separated CIDRs of trusted proxies (default `127.0.0.1/32,::1/128` on loopback).
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "CIDRS")]
    trusted_proxy_cidrs: Option<String>,

    /// Allow a PLAINTEXT remote listener on a non-loopback address (loud warning, no cookie login).
    #[cfg(feature = "remote")]
    #[arg(long)]
    insecure_allow_plaintext_remote: bool,

    /// Serve `admin`-class routes remotely (still requires an `admin`-scoped key).
    #[cfg(feature = "remote")]
    #[arg(long)]
    remote_admin: bool,

    /// Directory every remote path must stay inside (default: the download directory).
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "DIR")]
    remote_dest_root: Option<PathBuf>,

    /// Serve the Web UI and the API below this path, for example `/downdeck`. Use it behind a reverse
    /// proxy that forwards the path unchanged. `--public-origin` stays without a path.
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "PATH")]
    base_path: Option<String>,

    /// Ending of the session cookie's name (1-16 of `A-Z a-z 0-9 _ -`). Give each daemon on one
    /// host its own, or signing in to one signs out of the other.
    #[cfg(feature = "remote")]
    #[arg(long, value_name = "ID")]
    cookie_suffix: Option<String>,

    #[command(subcommand)]
    command: Option<DaemonCommand>,
}

#[derive(Debug, clap::Subcommand)]
enum DaemonCommand {
    /// Check a download receipt and exit. Starts no daemon, opens no socket and no database.
    ///
    /// Prints one JSON object. Exit code 0 means: the receipt is unchanged, its signer is this
    /// installation or the one named with `--signer`, and the file, if given, matches.
    VerifyReceipt {
        /// Print JSON. This is the only format.
        #[arg(long)]
        json: bool,
        /// The `.downdeck-receipt.json` file.
        receipt: PathBuf,
        /// The downloaded file to compare with the receipt.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
        /// Public key (Base64) of the installation that made the receipt, if not this one.
        #[arg(long, value_name = "PUBKEY_B64")]
        signer: Option<String>,
    },
    /// Create a remote API key directly in the local database (bootstrap before the first
    /// `--listen-remote` start, e.g. `docker run --rm ... downdeck-daemon remote-key create`).
    #[cfg(feature = "remote")]
    RemoteKey {
        #[command(subcommand)]
        action: RemoteKeyAction,
    },
}

#[cfg(feature = "remote")]
#[derive(Debug, clap::Subcommand)]
enum RemoteKeyAction {
    /// Generate a key, store only its Argon2id verifier, print the secret ONCE to stdout.
    Create {
        #[arg(long)]
        label: String,
        #[arg(long, default_value = "read", value_parser = ["read", "control", "admin"])]
        scope: String,
    },
}

fn main() {
    let args = DaemonCli::parse();
    // Before the runtime, the log and the application folders: this command only reads.
    if let Some(DaemonCommand::VerifyReceipt {
        json: _,
        receipt,
        file,
        signer,
    }) = &args.command
    {
        let own_key = resolve_app_dirs(
            args.portable.as_deref(),
            std::env::current_exe().ok().as_deref(),
        )
        .ok()
        .and_then(|dirs| dm_protocol::receipt::installation_key(&dirs.root_dir));
        let (report, valid) =
            dm_daemon::verify_receipt::check(receipt, file.as_deref(), signer.as_deref(), own_key);
        println!("{report}");
        std::process::exit(i32::from(!valid));
    }

    let worker_threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .max_blocking_threads(8)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("error: failed building Tokio runtime: {err}");
            std::process::exit(1);
        }
    };
    runtime.block_on(async_main(args));
}

async fn async_main(args: DaemonCli) {
    // `resolve_app_dirs` expects the full executable path (it calls `.parent()` internally).
    let exe_path = std::env::current_exe().ok();
    let app_dirs = match resolve_app_dirs(args.portable.as_deref(), exe_path.as_deref()) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed resolving application directories: {err}");
            std::process::exit(1);
        }
    };
    if args.stop {
        std::process::exit(i32::from(!stop_running(&app_dirs).await));
    }

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let log = LogFile::in_folder(&app_dirs.logs_dir);
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_ansi(false)
        .with_writer(std::io::stdout.and(move || log.clone()))
        .init();

    #[cfg(feature = "remote")]
    if let Some(DaemonCommand::RemoteKey { action }) = &args.command {
        match action {
            RemoteKeyAction::Create { label, scope } => {
                match create_remote_key(&app_dirs, label, scope).await {
                    Ok(()) => return,
                    Err(err) => {
                        eprintln!("error: {err}");
                        std::process::exit(1);
                    }
                }
            }
        }
    }

    info!(
        version = env!("CARGO_PKG_VERSION"),
        "downdeck-daemon starts"
    );
    let mut cfg = DaemonConfig::from_app_dirs(app_dirs);
    #[cfg(feature = "remote")]
    let shared = args.listen_remote.is_some();
    #[cfg(not(feature = "remote"))]
    let shared = false;
    cfg.started_by_hand = args.foreground || shared || args.dest_dir.is_some();
    cfg.choose_dest_dir(args.dest_dir, shared);
    #[cfg(feature = "remote")]
    if let Some(listen) = args.listen_remote {
        cfg.remote = Some(dm_ipc::remote::RemoteArgs {
            listen: Some(listen),
            tls_cert: args.tls_cert.clone(),
            tls_key: args.tls_key.clone(),
            public_origin: args.public_origin.clone(),
            trust_proxy: args.trust_proxy,
            trusted_proxy_cidrs: args.trusted_proxy_cidrs.clone(),
            insecure_allow_plaintext_remote: args.insecure_allow_plaintext_remote,
            remote_admin: args.remote_admin,
            remote_dest_root: args.remote_dest_root.clone(),
            base_path: args.base_path.clone(),
            cookie_suffix: args.cookie_suffix.clone(),
        });
    } else if args.tls_cert.is_some()
        || args.tls_key.is_some()
        || args.trust_proxy
        || args.insecure_allow_plaintext_remote
        || args.remote_admin
        || args.public_origin.is_some()
        || args.remote_dest_root.is_some()
        || args.base_path.is_some()
        || args.cookie_suffix.is_some()
        || args.trusted_proxy_cidrs.is_some()
    {
        error!("remote flags were given without --listen-remote; refusing to start");
        std::process::exit(1);
    }

    let runtime = match DaemonRuntime::start(cfg).await {
        Ok(rt) => rt,
        Err(err) => {
            error!(error = %err, "failed starting downdeck-daemon");
            std::process::exit(1);
        }
    };

    info!(
        endpoint = ?runtime.endpoint,
        foreground = args.foreground,
        "downdeck-daemon is ready"
    );

    let shutdown = runtime.shutdown.clone();
    tokio::spawn(async move {
        wait_for_os_signal().await;
        info!("received OS termination signal; initiating graceful shutdown");
        shutdown.cancel();
    });

    if let Err(err) = runtime.wait_and_shutdown().await {
        error!(error = %err, "daemon shutdown error");
        std::process::exit(1);
    }
}

/// `true` when no daemon of this data folder runs any more.
async fn stop_running(dirs: &dm_platform::AppDirs) -> bool {
    const LIMIT: Duration = Duration::from_secs(15);
    let is_over = || {
        !dirs.lock_path().exists()
            || dm_platform::SingleInstanceLock::try_acquire(&dirs.lock_path()).is_ok()
    };
    if is_over() {
        return true;
    }
    let asked = async {
        let client = dm_ipc::IpcClient::from_app_dirs(dirs)?;
        let timeout_ms = u64::try_from(LIMIT.as_millis()).unwrap_or(u64::MAX);
        client.shutdown(ShutdownRequest { timeout_ms }).await
    };
    if let Err(error) = asked.await {
        eprintln!("error: the running daemon does not answer: {error}");
        return false;
    }
    let deadline = tokio::time::Instant::now() + LIMIT;
    while tokio::time::Instant::now() < deadline {
        if is_over() {
            // The process ends a moment after it gave the lock back.
            tokio::time::sleep(Duration::from_millis(300)).await;
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("error: the running daemon did not end in time");
    false
}

#[cfg(feature = "remote")]
async fn create_remote_key(
    dirs: &dm_platform::AppDirs,
    label: &str,
    scope: &str,
) -> Result<(), String> {
    use dm_ipc::remote::keys::{generate_key, hash_secret, parse_key};

    let label = label.trim();
    if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
        return Err("--label must be 1..=64 characters without control characters".to_owned());
    }
    let scope = dm_protocol::v1::RemoteScope::parse(scope).ok_or("invalid --scope")?;
    let (store, _) = dm_db::SqliteStore::open(dm_db::DbConfig::new(dirs.db_path()))
        .map_err(|e| format!("cannot open the key database: {e}"))?;
    let generated = generate_key().map_err(|e| e.to_string())?;
    let secret = parse_key(&generated.full)
        .map(|p| p.secret.to_owned())
        .ok_or("generated key failed its self-check")?;
    let phc = tokio::task::spawn_blocking(move || hash_secret(&secret))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    store
        .insert_remote_key(dm_db::RemoteKeyRow {
            id8: generated.id8.clone(),
            label: label.to_owned(),
            scope: scope.as_str().to_owned(),
            phc,
            created_at,
            last_used_at: None,
            revoked_at: None,
        })
        .await
        .map_err(|e| format!("cannot store the key: {e}"))?;
    store.shutdown().await.map_err(|e| e.to_string())?;
    eprintln!(
        "created remote API key `{}` ({}) — shown ONCE, store it now:",
        generated.id8,
        scope.as_str()
    );
    println!("{}", generated.full);
    Ok(())
}

async fn wait_for_os_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
