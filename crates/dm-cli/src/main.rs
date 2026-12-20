#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
use dm_ipc::{IpcClient, IpcError};
use dm_platform::{AppDirs, AppMode, resolve_app_dirs};
use dm_protocol::Redacted;
use dm_protocol::v1::{
    CancelRequest, ChecksumAlgo, ChecksumSpec, DownloadEvent, DownloadState, EnqueueRequest,
    FilePresence, PriorityMode, ProxyScheme, ProxySpec, RefreshRequest, RelinkRequest,
    ResumeRequest, ShutdownRequest, VerifyRequest,
};

#[derive(Debug, Parser)]
#[command(
    name = "ezdl",
    version,
    about = "EASY DOWNLOAD — thin command-line client for ezdl-daemon"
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

    /// Fail instead of auto-spawning `ezdl-daemon` when stopped.
    #[arg(long, global = true)]
    no_autostart: bool,

    /// Target remote authenticated daemon (Phase 6 hook).
    #[arg(long, global = true, value_name = "URL")]
    remote: Option<String>,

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
enum Commands {
    /// Enqueue one or more download URLs (use `-` to read newline-separated URLs from stdin).
    Add {
        /// One or more URLs (or `-` for stdin).
        #[arg(required = true)]
        urls: Vec<String>,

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

    /// Pause one download or all active downloads cleanly (`dirty = 0`).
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
        /// Discard partial progress and restart cleanly from byte 0.
        #[arg(long)]
        restart: bool,
    },

    /// Cancel a download and remove its `.edpart` file.
    Cancel {
        /// Download ID.
        id: String,
        /// Preserve the `.edpart` file on disk.
        #[arg(long)]
        keep_partial: bool,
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
        /// Skip BLAKE3 verification before re-linking.
        #[arg(long)]
        no_verify: bool,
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
    },

    /// Manage the background `ezdl-daemon` process.
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },

    /// Explicitly register, inspect, or remove the browser Native Messaging host.
    NativeHost {
        #[command(subcommand)]
        action: NativeHostAction,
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
    /// Remove EASY DOWNLOAD native messaging manifests (preserves foreign entries).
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
    /// Start `ezdl-daemon` (detached by default, or `--foreground`).
    Start {
        #[arg(long)]
        foreground: bool,
    },
    /// Gracefully stop `ezdl-daemon`.
    Stop,
    /// Query daemon health status.
    Status,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(ref remote) = cli.remote {
        eprintln!(
            "error: `--remote {remote}` authenticated remote daemon mode is scheduled for Phase 6"
        );
        return ExitCode::from(2);
    }

    // `resolve_app_dirs` expects the full executable path (it calls `.parent()` internally).
    let exe_path = std::env::current_exe().ok();
    let dirs = match resolve_app_dirs(cli.portable.as_deref(), exe_path.as_deref()) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed resolving app dirs: {err}");
            return ExitCode::FAILURE;
        }
    };

    match run(cli, dirs).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn run(cli: Cli, dirs: AppDirs) -> Result<(), String> {
    if let Commands::Daemon { action } = cli.command {
        return handle_daemon_cmd(action, &dirs, cli.json, cli.quiet).await;
    }
    if let Commands::NativeHost { action } = cli.command {
        return handle_native_host_cmd(action, &dirs, cli.json);
    }

    let client = connect_or_autostart(&dirs, !cli.no_autostart).await?;

    match cli.command {
        Commands::Add {
            urls,
            dir,
            filename,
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
            let expanded_urls = expand_urls(urls)?;
            let parsed_headers = parse_headers(&headers)?;
            let parsed_proxy = proxy.as_deref().map(parse_proxy_spec).transpose()?;
            let parsed_checksum = checksum.as_deref().map(parse_checksum_spec).transpose()?;
            let parsed_bps = max_bps.as_deref().map(parse_rate_bps).transpose()?;
            let dest_dir = dir.map(|p| p.to_string_lossy().into_owned());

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
                                d.summary.final_path.as_deref().unwrap_or("-"),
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
                                dup.existing_id,
                                dup.final_path.as_deref().unwrap_or("-")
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
        Commands::Resume { id, all, restart } => {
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
            no_verify,
        } => {
            let resp = client
                .relink(
                    &id,
                    &RelinkRequest {
                        new_path: new_path.to_string_lossy().into_owned(),
                        verify_blake3: !no_verify,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else if !cli.quiet {
                println!(
                    "relinked {} -> {} ({:?})",
                    resp.id, resp.final_path, resp.file_presence
                );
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
                        detail.summary.filename
                    );
                }
            } else {
                let health = client.health().await.map_err(|e| e.to_string())?;
                if cli.json {
                    print_json(&health)?;
                } else {
                    println!(
                        "ezdl-daemon v{} pid={} portable={} active={} uptime={}ms",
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
            let parsed_state = state.as_deref().map(parse_cli_state).transpose()?;
            let resp = client
                .list_downloads(parsed_state, category.as_deref(), Some(limit), None)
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
                            item.filename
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
                            item.filename,
                            item.final_path.as_deref().unwrap_or("-")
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
        Commands::Verify { id, expected } => {
            let (algo, expected_hex) = match expected.as_deref() {
                Some(spec) => {
                    let parsed = parse_checksum_spec(spec)?;
                    (Some(parsed.algo), Some(parsed.hex))
                }
                None => (None, None),
            };
            let resp = client
                .verify(&id, &VerifyRequest { algo, expected_hex })
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&resp)?;
            } else if !cli.quiet {
                println!(
                    "verify {}: matched={} ({:?}={})",
                    id, resp.matched, resp.algo, resp.computed_hex
                );
            }
            if !resp.matched {
                return Err(format!("checksum mismatch for `{id}`"));
            }
            Ok(())
        }
        Commands::Daemon { .. } | Commands::NativeHost { .. } => unreachable!(),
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
                    println!("ezdl-daemon already running (pid={})", health.pid);
                }
                return Ok(());
            }

            if foreground {
                let mut cmd = build_daemon_command(dirs, true)?;
                let status = cmd
                    .status()
                    .map_err(|e| format!("failed launching ezdl-daemon: {e}"))?;
                if !status.success() {
                    return Err(format!("ezdl-daemon exited with {status}"));
                }
                Ok(())
            } else {
                let client = connect_or_autostart(dirs, true).await?;
                let health = client.health().await.map_err(|e| e.to_string())?;
                if json {
                    print_json(&health)?;
                } else if !quiet {
                    println!("started ezdl-daemon (pid={})", health.pid);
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
                println!("ezdl-daemon stopped");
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
        return Err("ezdl-daemon is not running (re-run without `--no-autostart` or run `ezdl daemon start`)".to_owned());
    }

    let (daemon_exe, daemon_args) = build_daemon_invocation(dirs, false)?;
    dm_platform::spawn_detached_background(&daemon_exe, &daemon_args)
        .map_err(|e| format!("failed auto-spawning ezdl-daemon: {e}"))?;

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
        "timed out waiting 3s for ezdl-daemon startup{}",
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
    if let Ok(override_path) = std::env::var("EZDL_DAEMON_BIN") {
        return Ok(PathBuf::from(override_path));
    }
    let current = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let bin_name = if cfg!(windows) {
        "ezdl-daemon.exe"
    } else {
        "ezdl-daemon"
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

fn print_json<T: serde::Serialize>(val: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(val).map_err(|e| e.to_string())?;
    println!("{text}");
    Ok(())
}
