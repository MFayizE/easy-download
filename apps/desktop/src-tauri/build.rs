/// Every app command the WebView may call. Tauri v2 turns each into an `allow-<name>` permission
/// that `capabilities/default.json` must grant explicitly (nothing is callable by default).
/// Keep in sync with `generate_handler!` in `src/lib.rs`; `scripts/check-tauri-security.mjs`
/// verifies the capability file grants exactly these (and no plugin permissions).
const APP_COMMANDS: &[&str] = &[
    "get_health",
    "get_stats",
    "get_connection_state",
    "retry_daemon",
    "list_downloads",
    "get_download_detail",
    "get_download_peers",
    "get_download_diagnostics",
    "get_recent_folders",
    "parse_curl_command",
    "search_history",
    "add_url",
    "pause_download",
    "resume_download",
    "cancel_download",
    "delete_download",
    "verify_download",
    "refresh_download",
    "relink_download",
    "reveal_in_folder",
    "open_file",
    "pause_all",
    "resume_all",
    "pick_directory",
    "pick_file",
    "get_settings",
    "update_settings",
    "list_rules",
    "create_rule",
    "update_rule",
    "delete_rule",
    "test_routing_rule",
    "get_schedule",
    "update_schedule",
    "set_inspected_download",
    "get_portable_status",
    "get_ui_preferences",
    "update_ui_preferences",
    "toggle_drop_basket",
    "close_drop_basket",
    "get_basket_recent",
    "get_save_prompt",
    "pick_save_folder",
    "finish_save_prompt",
    "discard_save_prompt",
    "get_progress_window",
    "arrange_progress_window",
    "set_progress_options",
    "dismiss_progress",
    "open_downdeck",
    "set_speed_limit",
    "take_pending_urls",
    "check_for_updates",
    "download_update",
    "open_downloaded_update",
    "native_host_status",
    "native_host_install_plan",
    "native_host_install",
    "native_host_uninstall",
    "open_log_folder",
    "open_extension_folder",
    "open_extension_store",
    "open_release_page",
    "list_sidecars",
    "install_sidecar",
    "approve_sidecar_path",
    "remove_sidecar",
    "check_sidecar_update",
    "rollback_sidecar",
    "get_postproc_settings",
    "update_postproc_settings",
    "vault_set_secret",
    "vault_delete_secret",
    "extract_download",
    "preview_media",
    "set_power_action",
    "trigger_power_action_now",
    "get_clipboard_monitor",
    "set_clipboard_monitor",
    "get_start_with_computer",
    "set_start_with_computer",
    "get_network_settings",
    "update_network_settings",
    "list_network_interfaces",
    "approve_sftp_host_key",
    "enqueue_metalink",
    "enqueue_torrent",
    "list_remotes",
    "add_remote",
    "delete_remote",
    "handoff_download",
    "list_signing_keys",
    "add_signing_key",
    "delete_signing_key",
    "export_receipt",
    "get_app_info",
    "enqueue_torrent_file",
    "enqueue_metalink_file",
    "inspect_stream",
    "enqueue_stream",
    "verify_receipt_file",
    "quit_app",
    "quit_and_stop_daemon",
    "get_disk_space",
];

/// The extension for browsers without a listing in a store, made by `npm run build:manual`.
const EXTENSION_DIR: &str = "../../extension/.output/chrome-mv3-manual";

/// Writes `extension_files.rs`: names and contents of the extension. Without a build of the extension the
/// list is empty, and the application does not offer to add it. A release must have it.
fn embed_extension() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={EXTENSION_DIR}");
    println!("cargo:rerun-if-env-changed=DOWNDECK_REQUIRE_EXTENSION");
    let root = std::path::Path::new(EXTENSION_DIR);
    let mut files = Vec::new();
    if root.join("manifest.json").is_file() {
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if let Ok(name) = path.strip_prefix(root) {
                    let name = name.to_string_lossy().replace('\\', "/");
                    files.push((name, std::fs::canonicalize(&path)?));
                }
            }
        }
    } else if std::env::var_os("DOWNDECK_REQUIRE_EXTENSION").is_some() {
        panic!("{EXTENSION_DIR} is missing: run `npm run build:manual` in apps/extension");
    }
    files.sort();
    let lines: Vec<String> = files
        .iter()
        .map(|(name, path)| {
            let path = path.display().to_string();
            format!("    ({name:?}, include_bytes!({path:?})),\n")
        })
        .collect();
    let list = lines.concat();
    let out = std::env::var("OUT_DIR").map_err(std::io::Error::other)?;
    std::fs::write(
        std::path::Path::new(&out).join("extension_files.rs"),
        format!("pub static EXTENSION_FILES: &[(&str, &[u8])] = &[\n{list}];\n"),
    )
}

fn main() {
    if let Err(err) = embed_extension() {
        panic!("the extension could not be embedded: {err}");
    }
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(APP_COMMANDS));
    if let Err(err) = tauri_build::try_build(attributes) {
        panic!("tauri-build failed: {err:#}");
    }
}
