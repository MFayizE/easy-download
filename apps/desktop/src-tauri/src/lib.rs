//! EASY DOWNLOAD desktop shell (Milestone 2.1 scaffold).
//!
//! Thin Tauri v2 client of `ezdl-daemon`. All daemon access will live in this Rust backend via
//! `dm-ipc` (`client`); the WebView never receives tokens, sockets, or raw filesystem access.
//! `tauri-plugin-{dialog,opener,notification}` are registered here but are invoked strictly from
//! Rust commands (no WebView capability is granted, no `@tauri-apps/plugin-*` npm package).

use std::path::PathBuf;

use tauri::utils::config::AppDirectoriesOverride;

/// Marker file name placed next to the executable to enable portable mode.
pub const PORTABLE_MARKER: &str = "portable";
/// Environment variable that also enables portable mode (any non-empty value).
pub const PORTABLE_ENV: &str = "EZDL_PORTABLE";
/// Directory (next to the executable) that holds all app data in portable mode.
pub const PORTABLE_DATA_DIR: &str = "data";

/// Local daemon IPC client (hyper + tokio-tungstenite over UDS / Windows Named Pipe, no TLS stack).
/// M2.2 wires this into the typed Tauri command set; the WebView never touches it.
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

/// Resolves the portable data root (`<exe dir>/data`) when portable mode is requested.
///
/// Portable mode is active when the `portable` marker file exists next to the executable or
/// `EZDL_PORTABLE` is set to a non-empty value.
#[must_use]
pub fn portable_data_root(exe_dir: &std::path::Path, env_flag: Option<&str>) -> Option<PathBuf> {
    let flagged = env_flag.is_some_and(|v| !v.is_empty());
    (flagged || exe_dir.join(PORTABLE_MARKER).is_file()).then(|| exe_dir.join(PORTABLE_DATA_DIR))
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
/// Panics (process exit) if the Tauri runtime fails to start, which is unrecoverable.
pub fn run() {
    let mut context = tauri::generate_context!();

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let env_flag = std::env::var(PORTABLE_ENV).ok();
        if let Some(root) = portable_data_root(exe_dir, env_flag.as_deref()) {
            apply_portable_override(&mut context, root);
        }
    }

    tauri::Builder::default()
        // Single-instance MUST be registered first. M2.2 forwards validated URL args.
        .plugin(tauri_plugin_single_instance::init(|_app, _argv, _cwd| {}))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .run(context)
        .expect("error while running EASY DOWNLOAD desktop");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_inactive_by_default() {
        let dir = std::env::temp_dir().join("ezdl-portable-test-none");
        assert!(portable_data_root(&dir, None).is_none());
        assert!(portable_data_root(&dir, Some("")).is_none());
    }

    #[test]
    fn portable_env_flag_selects_data_dir() {
        let dir = std::path::Path::new("/opt/ezdl");
        assert_eq!(portable_data_root(dir, Some("1")), Some(dir.join("data")));
    }

    #[test]
    fn portable_marker_file_selects_data_dir() {
        let dir = std::env::temp_dir().join(format!("ezdl-portable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join(PORTABLE_MARKER), b"").expect("marker");
        assert_eq!(portable_data_root(&dir, None), Some(dir.join("data")));
        std::fs::remove_dir_all(&dir).ok();
    }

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
