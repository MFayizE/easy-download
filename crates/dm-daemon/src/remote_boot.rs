//! Fail-closed boot of the optional authenticated remote listener (feature `remote`).

use std::path::Path;
use std::sync::Arc;

use dm_db::SqliteStore;
use dm_ipc::remote::{RemoteArgs, RemoteConfig, RemoteListener, RemoteState, load_server_config};
use tracing::{info, warn};

/// Everything the daemon needs to serve the remote listener.
pub struct RemoteBoot {
    pub state: Arc<RemoteState>,
    pub listener: RemoteListener,
}

/// Validates every startup precondition (flags, key-file permissions, PEM, API keys, bind) and
/// returns the ready listener. Every error names the offending flag and aborts daemon start.
pub async fn prepare(
    args: &RemoteArgs,
    default_dest_root: &Path,
    store: &SqliteStore,
) -> Result<RemoteBoot, String> {
    let mut cfg =
        RemoteConfig::resolve(args, default_dest_root.to_path_buf()).map_err(|e| e.to_string())?;

    let tls = if cfg.tls {
        let (Some(cert_path), Some(key_path)) = (&args.tls_cert, &args.tls_key) else {
            return Err("--tls-cert: certificate and key are both required".to_owned());
        };
        match dm_platform::file_is_owner_only(key_path) {
            Ok(true) => {}
            Ok(false) => {
                return Err(format!(
                    "--tls-key: `{}` is readable by other accounts (group/world-readable file mode or a DACL granting \
                     anyone but the current user); restrict it to the owner (chmod 600) and retry",
                    key_path.display()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "--tls-key: cannot inspect `{}`: {e}",
                    key_path.display()
                ));
            }
        }
        let cert_pem = std::fs::read(cert_path)
            .map_err(|e| format!("--tls-cert: cannot read `{}`: {e}", cert_path.display()))?;
        let key_pem = std::fs::read(key_path)
            .map_err(|e| format!("--tls-key: cannot read `{}`: {e}", key_path.display()))?;
        Some(
            load_server_config(&cert_pem, &key_pem)
                .map_err(|e| format!("--tls-cert/--tls-key: {e}"))?,
        )
    } else {
        None
    };

    let active = store
        .count_active_remote_keys()
        .await
        .map_err(|e| format!("--listen-remote: cannot read the API key store: {e}"))?;
    if active == 0 {
        return Err("--listen-remote: no active API keys exist (there is no anonymous mode); create one with \
                    `downdeck-daemon remote-key create --label <name> --scope read|control|admin` or \
                    `downdeck remote key create` against a local daemon, then restart"
            .to_owned());
    }

    std::fs::create_dir_all(&cfg.dest_root).map_err(|e| {
        format!(
            "--remote-dest-root: cannot create `{}`: {e}",
            cfg.dest_root.display()
        )
    })?;
    cfg.dest_root = std::fs::canonicalize(&cfg.dest_root).map_err(|e| {
        format!(
            "--remote-dest-root: cannot resolve `{}`: {e}",
            cfg.dest_root.display()
        )
    })?;

    if cfg.insecure {
        warn!(
            listen = %cfg.listen,
            "INSECURE: remote listener is PLAINTEXT on a non-loopback address (--insecure-allow-plaintext-remote); \
             credentials and downloads are exposed to the network; browser cookie login is disabled"
        );
    } else if !cfg.cookie_login {
        warn!("browser sign-in is disabled: it needs HTTPS (or --trust-proxy) and --public-origin");
    }
    // Only a configured trusted proxy is exempt from the per-IP connection cap.
    let trusted = if cfg.trust_proxy {
        cfg.trusted_proxy_cidrs.clone()
    } else {
        Vec::new()
    };
    let listener = RemoteListener::bind(cfg.listen, tls, trusted)
        .await
        .map_err(|e| format!("--listen-remote: cannot bind {}: {e}", cfg.listen))?;
    info!(
        listen = %cfg.listen,
        tls = cfg.tls,
        trust_proxy = cfg.trust_proxy,
        cookie_login = cfg.cookie_login,
        admin_routes = cfg.remote_admin,
        dest_root = %cfg.dest_root.display(),
        base_path = cfg.base_path.as_deref().unwrap_or("/"),
        active_keys = active,
        "remote listener ready"
    );
    let state = RemoteState::new(cfg).map_err(|e| format!("remote state init failed: {e}"))?;
    Ok(RemoteBoot { state, listener })
}
