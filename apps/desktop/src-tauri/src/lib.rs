//! Downdeck desktop shell (Milestone 2.2): a thin Tauri v2 client of `downdeck-daemon`.
//!
//! * All daemon access happens in this Rust backend via `dm-ipc` (`client`). The WebView never
//!   receives the bearer token, pipe/socket names, or filesystem access ([`commands`]).
//! * `tauri-plugin-{dialog,opener,notification}` are registered but only ever called from Rust; no
//!   WebView capability exists for them and no `@tauri-apps/plugin-*` npm package is installed.
//! * Closing/minimizing to the tray **destroys** the window ([`window::destroy_to_tray`]) so the
//!   WebView process is freed; the tray host stays alive via the `ExitRequested` guard in [`run`].

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod bench_ui;
pub mod bridge;
pub mod clipboard;
pub mod commands;
pub mod daemon;
pub mod lifecycle;
pub mod notifications;
pub mod portable;
pub mod state;
pub mod tray;
pub mod ui_state;
pub mod updater;
pub mod validate;
pub mod window;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use dm_platform::PORTABLE_ENV_VAR;
use tauri::utils::config::AppDirectoriesOverride;
use tauri::{Emitter, Manager, RunEvent};

use crate::daemon::{CONNECT_TIMEOUT, ConnectionState, SidecarSpawner, Supervisor};
use crate::state::{AppState, PortableInfo};
use crate::ui_state::UiStore;

/// Local daemon IPC client type (hyper + tokio-tungstenite over UDS / Windows Named Pipe; no TLS).
pub type DaemonClient = dm_ipc::IpcClient;

/// Verifies a detached minisign (Ed25519) signature over `data` (ADR-005 addendum, M2.6 updater).
///
/// `public_key_b64` is the compiled-in release public key (a labelled dev/test key during
/// Phase 2 development). Legacy non-prehashed signatures are rejected.
///
/// # Errors
/// Returns the verification failure reason as text for logging; callers MUST treat any `Err` as
/// "reject the update".
pub fn verify_detached(
    public_key_b64: &str,
    signature_text: &str,
    data: &[u8],
) -> Result<(), String> {
    let key = minisign_verify::PublicKey::from_base64(public_key_b64).map_err(|e| e.to_string())?;
    let sig = minisign_verify::Signature::decode(signature_text).map_err(|e| e.to_string())?;
    key.verify(data, &sig, false).map_err(|e| e.to_string())
}

/// Daemon HTTP API major version this build speaks (re-exported from `dm-protocol`).
#[must_use]
pub const fn daemon_api_version() -> u32 {
    dm_protocol::API_VERSION
}

/// Applies `AppDirectoriesOverride::Root` (ADR-005 portable mode) to the Tauri context config.
///
/// `Root` makes config, data and local-data resolve to the path, cache to `<path>/caches`, logs to
/// `<path>/logs`. `WebviewWindowBuilder::data_directory` is deliberately left unset.
pub fn apply_portable_override<R: tauri::Runtime>(context: &mut tauri::Context<R>, root: PathBuf) {
    context.config_mut().app.app_directories_override = Some(AppDirectoriesOverride::Root(root));
}

/// Runs the desktop application.
///
/// # Panics
/// Never panics on expected failures; unrecoverable start-up errors print to stderr and exit `1`.
pub fn run() {
    if let Err(err) = try_run() {
        eprintln!("downdeck-desktop: fatal start-up error: {err}");
        std::process::exit(1);
    }
}

#[allow(clippy::too_many_lines)]
fn try_run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let exe = std::env::current_exe().ok();
    let env_portable = std::env::var_os(PORTABLE_ENV_VAR);

    // Same resolver as `downdeck` / `downdeck-daemon` (dm-platform): shell and daemon never disagree.
    let dirs = portable::resolve_dirs(args.clone(), exe.as_deref(), env_portable.as_deref())?;
    let bench_cfg = bench_ui::parse_args(&args);
    let launch_urls = window::validate_forwarded_args(
        &args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
    );

    let mut context = tauri::generate_context!();
    if dirs.is_portable() {
        std::fs::create_dir_all(&dirs.root_dir)?;
        apply_portable_override(&mut context, dirs.root_dir.clone());
    }

    let setup_dirs = dirs.clone();
    let app = tauri::Builder::default()
        // Single-instance MUST be registered first.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            window::on_second_instance(app, &argv);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_health,
            commands::get_stats,
            commands::get_connection_state,
            commands::retry_daemon,
            commands::list_downloads,
            commands::get_download_detail,
            commands::get_download_peers,
            commands::get_download_diagnostics,
            commands::get_recent_folders,
            commands::parse_curl_command,
            commands::search_history,
            commands::add_url,
            commands::pause_download,
            commands::resume_download,
            commands::cancel_download,
            commands::delete_download,
            commands::verify_download,
            commands::refresh_download,
            commands::relink_download,
            commands::reveal_in_folder,
            commands::open_file,
            commands::pause_all,
            commands::resume_all,
            commands::pick_directory,
            commands::pick_file,
            commands::get_settings,
            commands::update_settings,
            commands::list_rules,
            commands::create_rule,
            commands::update_rule,
            commands::delete_rule,
            commands::test_routing_rule,
            commands::get_schedule,
            commands::update_schedule,
            commands::set_inspected_download,
            commands::get_portable_status,
            commands::get_ui_preferences,
            commands::update_ui_preferences,
            commands::toggle_drop_basket,
            commands::close_drop_basket,
            commands::get_basket_recent,
            commands::take_pending_urls,
            commands::check_for_updates,
            commands::download_update,
            commands::open_downloaded_update,
            commands::native_host_status,
            commands::native_host_install_plan,
            commands::native_host_install,
            commands::native_host_uninstall,
            commands::list_sidecars,
            commands::install_sidecar,
            commands::approve_sidecar_path,
            commands::remove_sidecar,
            commands::check_sidecar_update,
            commands::rollback_sidecar,
            commands::get_postproc_settings,
            commands::update_postproc_settings,
            commands::vault_set_secret,
            commands::vault_delete_secret,
            commands::extract_download,
            commands::preview_media,
            commands::set_power_action,
            commands::trigger_power_action_now,
            commands::get_clipboard_monitor,
            commands::set_clipboard_monitor,
            commands::get_network_settings,
            commands::update_network_settings,
            commands::list_network_interfaces,
            commands::approve_sftp_host_key,
            commands::enqueue_metalink,
            commands::enqueue_torrent,
            commands::list_remotes,
            commands::add_remote,
            commands::delete_remote,
            commands::handoff_download,
            commands::list_signing_keys,
            commands::add_signing_key,
            commands::delete_signing_key,
            commands::export_receipt,
            commands::get_app_info,
            commands::enqueue_torrent_file,
            commands::enqueue_metalink_file,
            commands::inspect_stream,
            commands::enqueue_stream,
            commands::verify_receipt_file,
            commands::quit_app,
            commands::quit_and_stop_daemon,
        ])
        .setup(move |app| {
            let ui_path = ui_state::file_path(&setup_dirs, &app.path().app_local_data_dir()?);

            let handle = app.handle().clone();
            let supervisor = Arc::new(Supervisor::new(
                setup_dirs.clone(),
                Arc::new(SidecarSpawner),
                CONNECT_TIMEOUT,
                Box::new(move |state: &ConnectionState| {
                    let _ = handle.emit("daemon-connection", state);
                }),
            ));
            app.manage(AppState::new(
                Arc::clone(&supervisor),
                PortableInfo::from_dirs(&setup_dirs),
                UiStore::load(ui_path),
                launch_urls.clone(),
            ));

            // Tray is best-effort: without one the shell falls back to normal minimize/quit.
            if let Ok(tray) = tray::init(app.handle()) {
                app.manage(tray);
            }

            window::create_main_window(app.handle())?;

            if let Some(cfg) = bench_cfg.clone() {
                bench_ui::spawn(app.handle().clone(), cfg);
            }

            let sup_for_connect = Arc::clone(&supervisor);
            let sup_for_bridge = Arc::clone(&supervisor);
            let bridge_app = app.handle().clone();
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                sup_for_connect.connect().await;
                let bridge = bridge::EventBridge::start(bridge_app, sup_for_bridge);
                if let Some(state) = app_handle.try_state::<AppState>()
                    && let Ok(mut guard) = state.bridge.lock()
                {
                    *guard = Some(bridge);
                }
            });
            Ok(())
        })
        .build(context)?;

    app.run(|app, event| {
        if let RunEvent::ExitRequested { code, api, .. } = event {
            let explicit = app
                .try_state::<AppState>()
                .is_some_and(|s| s.explicit_quit.load(Ordering::SeqCst));
            // `code == None`: the last window was destroyed. Keep the tray host resident unless
            // the user explicitly quit.
            if code.is_none() && !explicit {
                api.prevent_exit();
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Public test vector from the `minisign-verify 0.3.2` crate documentation (message: "test").
    const VECTOR_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const VECTOR_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";

    #[test]
    fn minisign_vector_verifies() {
        assert!(verify_detached(VECTOR_PUBKEY, VECTOR_SIG, b"test").is_ok());
    }

    #[test]
    fn minisign_rejects_tampered_data_and_garbage() {
        assert!(verify_detached(VECTOR_PUBKEY, VECTOR_SIG, b"tesT").is_err());
        assert!(verify_detached(VECTOR_PUBKEY, "not a signature", b"test").is_err());
        assert!(verify_detached("not-a-key", VECTOR_SIG, b"test").is_err());
    }

    #[test]
    fn protocol_api_version_is_v1() {
        assert_eq!(daemon_api_version(), 1);
    }
}
