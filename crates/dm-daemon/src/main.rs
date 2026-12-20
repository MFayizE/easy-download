#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_platform::resolve_app_dirs;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "ezdl-daemon",
    version,
    about = "Headless download engine daemon for EASY DOWNLOAD"
)]
struct DaemonCli {
    /// Force portable mode rooted at `<DIR>` (`<DIR>/data/{db,config,logs,run}`).
    #[arg(long, value_name = "DIR")]
    portable: Option<PathBuf>,

    /// Run in foreground (for systemd, Docker, or debugging).
    #[arg(long)]
    foreground: bool,

    /// Override default download destination directory.
    #[arg(long, value_name = "DIR")]
    dest_dir: Option<PathBuf>,
}

fn main() {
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
    runtime.block_on(async_main());
}

async fn async_main() {
    let args = DaemonCli::parse();

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    // `resolve_app_dirs` expects the full executable path (it calls `.parent()` internally).
    let exe_path = std::env::current_exe().ok();
    let app_dirs = match resolve_app_dirs(args.portable.as_deref(), exe_path.as_deref()) {
        Ok(d) => d,
        Err(err) => {
            error!(error = %err, "failed resolving application directories");
            std::process::exit(1);
        }
    };

    let mut cfg = DaemonConfig::from_app_dirs(app_dirs);
    if let Some(dest) = args.dest_dir {
        cfg.default_dest_dir = dest;
    }

    let runtime = match DaemonRuntime::start(cfg).await {
        Ok(rt) => rt,
        Err(err) => {
            error!(error = %err, "failed starting ezdl-daemon");
            std::process::exit(1);
        }
    };

    info!(
        endpoint = ?runtime.endpoint,
        foreground = args.foreground,
        "ezdl-daemon is ready"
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
