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
    "take_pending_urls",
    "check_for_updates",
    "download_update",
    "open_downloaded_update",
    "native_host_status",
    "native_host_install_plan",
    "native_host_install",
    "native_host_uninstall",
    "quit_app",
    "quit_and_stop_daemon",
];

fn main() {
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(APP_COMMANDS));
    if let Err(err) = tauri_build::try_build(attributes) {
        panic!("tauri-build failed: {err:#}");
    }
}
