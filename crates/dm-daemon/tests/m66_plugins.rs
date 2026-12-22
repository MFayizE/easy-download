//! M6.6: `/v1/plugins*` over the real local IPC and `post_hook` execution in the real sandbox.
#![allow(clippy::unwrap_used)]

use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;

async fn start() -> (tempfile::TempDir, DaemonRuntime, IpcClient) {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = resolve_app_dirs(Some(tmp.path()), None).unwrap();
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .unwrap();
    let client = IpcClient::from_app_dirs(&dirs).unwrap();
    for _ in 0..200 {
        if client.health().await.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    (tmp, runtime, client)
}

#[cfg(not(feature = "plugins"))]
#[tokio::test(flavor = "multi_thread")]
async fn default_build_answers_not_found_for_plugin_routes() {
    let (_tmp, runtime, client) = start().await;
    let err = client.plugin_list().await.unwrap_err().to_string();
    assert!(err.contains("plugins"), "{err}");
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.unwrap();
}

#[cfg(feature = "plugins")]
mod enabled {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;

    use dm_daemon::plugins_api::{CompletedMetadata, PluginService};
    use dm_plugins::supervisor::{NetFetcher, PluginSupervisor};
    use dm_protocol::v1::PluginInstallRequest;

    use super::start;

    fn example(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/plugins")
            .join(name)
            .canonicalize()
            .unwrap()
    }

    /// Builds the feature-free sandbox binary and returns its path.
    fn host_binary() -> PathBuf {
        let out = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "dm-plugins",
                "--bin",
                "ezdl-plugin-host",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find_map(|v| {
                (v["reason"] == "compiler-artifact" && v["target"]["name"] == "ezdl-plugin-host")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("ezdl-plugin-host path")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn install_approve_enable_disable_remove_over_local_ipc() {
        let (_tmp, runtime, client) = start().await;
        assert_eq!(client.plugin_list().await.unwrap().items.len(), 0);

        let mut req = PluginInstallRequest {
            dir: example("example-post-hook").to_string_lossy().into_owned(),
            allow_unsigned: false,
            approve_sha256: None,
        };
        // Preview installs nothing.
        let preview = client.plugin_install(&req).await.unwrap();
        assert!(!preview.installed);
        assert_eq!(preview.plugin.signature_status, "verified");
        assert_eq!(client.plugin_list().await.unwrap().items.len(), 0);
        // A wrong approval installs nothing.
        req.approve_sha256 = Some("0".repeat(64));
        assert!(client.plugin_install(&req).await.is_err());
        req.approve_sha256 = Some(preview.plugin.wasm_sha256.clone());
        assert!(client.plugin_install(&req).await.unwrap().installed);

        let list = client.plugin_list().await.unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].integrity, "ok");
        assert!(list.items[0].enabled);

        let p = client
            .plugin_set_enabled("example-post-hook", false)
            .await
            .unwrap();
        assert!(!p.enabled);
        assert!(
            client
                .plugin_set_enabled("example-post-hook", true)
                .await
                .unwrap()
                .enabled
        );
        assert!(client.plugin_set_enabled("nope", true).await.is_err());

        // Relative directories are refused.
        req.dir = "examples/plugins/example-post-hook".into();
        assert!(client.plugin_install(&req).await.is_err());

        client.plugin_remove("example-post-hook").await.unwrap();
        assert_eq!(client.plugin_list().await.unwrap().items.len(), 0);
        runtime.shutdown.cancel();
        runtime.wait_and_shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn post_hook_runs_in_the_sandbox_for_completed_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let service = PluginService::with_parts(
            tmp.path().join("plugins"),
            PluginSupervisor::new(host_binary(), Arc::new(NetFetcher::new().unwrap())),
        );
        let dir = example("example-post-hook");
        let (preview, _) = service.registry().preview(&dir, false).unwrap();
        service
            .registry()
            .install(&dir, false, &preview.manifest.wasm_sha256)
            .unwrap();
        let meta = CompletedMetadata {
            filename: "a.zip".into(),
            total_bytes: 3,
            blake3: "ab".into(),
            sha256: String::new(),
            category: "archive".into(),
        };
        let out = service.run_post_hooks(&meta).await;
        assert_eq!(out.len(), 1);
        assert!(
            out[0].1.output.contains("\"archive\""),
            "{}",
            out[0].1.output
        );
        service
            .registry()
            .set_enabled("example-post-hook", false)
            .unwrap();
        assert!(service.run_post_hooks(&meta).await.is_empty());
    }
}
