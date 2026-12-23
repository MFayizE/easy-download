//! M6.6: `/v1/plugins*` over the real local IPC and `post_hook` execution in the real sandbox.
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;

use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{DownloadState, EnqueueRequest};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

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

/// A tiny HTTP/1.1 server answering every `HEAD`/`GET` with the same body (no ranges).
async fn serve(body: &'static [u8]) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0u8; 4096];
                let n = stream.read(&mut request).await.unwrap_or(0);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                if !request[..n].starts_with(b"HEAD") {
                    let _ = stream.write_all(body).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    addr
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verified_sha256_download_records_its_computed_sha256() {
    const BODY: &[u8] = b"m67 verified sha256 payload";
    let digest: String = Sha256::digest(BODY).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    let addr = serve(BODY).await;
    let (tmp, runtime, client) = start().await;
    let request: EnqueueRequest = serde_json::from_value(serde_json::json!({
        "url": format!("http://{addr}/verified.bin"),
        "dest_dir": tmp.path().join("dl"),
        "expected_checksum": { "algo": "sha256", "hex": digest.to_ascii_uppercase() },
        "allow_private_network": true,
    }))
    .unwrap();
    let id = client.enqueue(&request).await.unwrap().id;
    let mut detail = client.get_download(&id).await.unwrap();
    for _ in 0..400 {
        if detail.summary.state == DownloadState::Completed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        detail = client.get_download(&id).await.unwrap();
    }
    assert_eq!(detail.summary.state, DownloadState::Completed, "{detail:?}");
    assert_eq!(detail.computed_sha256.as_deref(), Some(digest.as_str()));
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.unwrap();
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
    use std::future::Future;
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use dm_daemon::plugins_api::{CompletedMetadata, PluginService};
    use dm_net::dm_core::error::NetError;
    use dm_net::dm_core::traits::DnsResolver;
    use dm_net::{SecureHttpTransport, TransportConfig};
    use dm_platform::{NetworkBindingPolicy, NetworkInterface};
    use dm_plugins::supervisor::{
        BoxFuture, FetchError, HttpFetcher, NetFetcher, PluginSupervisor,
    };
    use dm_protocol::v1::{PluginExtractResponse, PluginInstallRequest};
    use sha2::{Digest as _, Sha256};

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
                "downdeck-plugin-host",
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
                (v["reason"] == "compiler-artifact"
                    && v["target"]["name"] == "downdeck-plugin-host")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("downdeck-plugin-host path")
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

    /// Removes the signature so an edited copy of an example can be installed as unsigned.
    fn unsigned_copy(dir: &Path, example_name: &str, edit: impl FnOnce(&mut serde_json::Value)) {
        let source = example(example_name);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::copy(source.join("plugin.wasm"), dir.join("plugin.wasm")).unwrap();
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(source.join("manifest.json")).unwrap()).unwrap();
        let object = manifest.as_object_mut().unwrap();
        object.remove("signature_ed25519_b64");
        object.remove("signer_pubkey_ed25519_b64");
        edit(&mut manifest);
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn install(service: &PluginService, dir: &Path, allow_unsigned: bool) {
        let (preview, _) = service.registry().preview(dir, allow_unsigned).unwrap();
        service
            .registry()
            .install(dir, allow_unsigned, &preview.manifest.wasm_sha256)
            .unwrap();
    }

    fn metadata() -> CompletedMetadata {
        CompletedMetadata {
            filename: "a.zip".into(),
            total_bytes: 3,
            blake3: "ab".into(),
            sha256: "c".repeat(64),
            category: "archive".into(),
        }
    }

    struct Index;
    impl HttpFetcher for Index {
        fn get<'a>(
            &'a self,
            _url: &'a str,
            _max_bytes: usize,
            _deadline: Duration,
        ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
            Box::pin(async { Ok(b"<a href=\"https://cdn.example.test/file.iso\">".to_vec()) })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn extract_returns_the_plugins_candidates_and_refuses_credential_urls() {
        let tmp = tempfile::tempdir().unwrap();
        let service = PluginService::with_parts(
            tmp.path().join("plugins"),
            PluginSupervisor::new(host_binary(), Arc::new(Index)),
        );
        install(&service, &example("example-extractor"), false);
        let id = || "example-extractor".to_owned();
        let result = service
            .extract(id(), "https://cdn.example.test/")
            .await
            .unwrap();
        assert_eq!(
            result.output,
            serde_json::json!({ "candidates": ["https://cdn.example.test/file.iso"] })
        );
        assert_eq!(result.http_calls, 1);
        for bad in [
            "https://user:pw@cdn.example.test/",
            "file:///etc/passwd",
            "",
        ] {
            assert!(service.extract(id(), bad).await.is_err(), "{bad}");
        }
    }

    /// `post_hook` is only run for plugins granted `read_completed_metadata`; the others get no
    /// process and therefore no data at all. Granted plugins receive the real SHA-256.
    #[tokio::test(flavor = "multi_thread")]
    async fn post_hook_needs_the_metadata_capability_and_receives_the_sha256() {
        let tmp = tempfile::tempdir().unwrap();
        let spawned = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&spawned);
        let service = PluginService::with_parts(
            tmp.path().join("plugins"),
            PluginSupervisor::new(host_binary(), Arc::new(Index)).with_spawn_observer(Arc::new(
                move |_| {
                    counter.fetch_add(1, Ordering::SeqCst);
                },
            )),
        );
        let denied = tmp.path().join("denied");
        unsigned_copy(&denied, "example-post-hook", |m| {
            m["capabilities"]["read_completed_metadata"] = false.into();
        });
        install(&service, &denied, true);
        assert!(service.run_post_hooks(&metadata()).await.is_empty());
        assert_eq!(spawned.load(Ordering::SeqCst), 0);

        // An echo module shows exactly what a granted plugin is handed.
        let echo = tmp.path().join("echo");
        let wasm = wat::parse_str(
            r#"(module (memory (export "memory") 2)
                 (func (export "downdeck_alloc") (param i32) (result i32) (i32.const 1024))
                 (func (export "downdeck_post_hook") (param $p i32) (param $n i32) (result i64)
                   (i64.or (i64.shl (i64.extend_i32_u (local.get $p)) (i64.const 32))
                           (i64.extend_i32_u (local.get $n)))))"#,
        )
        .unwrap();
        let digest = Sha256::digest(&wasm)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat();
        unsigned_copy(&echo, "example-post-hook", |m| {
            m["id"] = "echo".into();
            m["wasm_sha256"] = digest.clone().into();
        });
        std::fs::write(echo.join("plugin.wasm"), &wasm).unwrap();
        install(&service, &echo, true);
        let out = service.run_post_hooks(&metadata()).await;
        assert_eq!(out.len(), 1);
        let seen: serde_json::Value = serde_json::from_str(&out[0].1.output).unwrap();
        assert_eq!(seen["sha256"], "c".repeat(64));
        let mut keys: Vec<&String> = seen.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["blake3", "category", "filename", "sha256", "total_bytes"]
        );
    }

    struct Counting(Arc<AtomicU32>);
    impl DnsResolver for Counting {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, NetError>> + Send + 'a>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(vec![SocketAddr::from(([127, 0, 0, 1], 9))]) })
        }
    }

    /// The daemon's plugin wiring follows the live transport, VPN kill-switch included.
    #[tokio::test(flavor = "multi_thread")]
    async fn plugin_service_obeys_a_kill_switch_armed_after_wiring() {
        let tmp = tempfile::tempdir().unwrap();
        let lookups = Arc::new(AtomicU32::new(0));
        let transport = SecureHttpTransport::with_resolver(
            Arc::new(Counting(Arc::clone(&lookups))),
            TransportConfig::default(),
        )
        .unwrap();
        let service =
            PluginService::with_transport(tmp.path().join("plugins"), host_binary(), &transport);
        install(&service, &example("example-extractor"), false);
        transport.set_network_binding(NetworkBindingPolicy {
            bind_interface: Some(NetworkInterface::by_name("downdeck-no-such-nic0")),
            vpn_kill_switch: true,
        });
        let result = service
            .extract("example-extractor".to_owned(), "https://cdn.example.test/")
            .await
            .unwrap();
        assert_eq!(result.output, serde_json::json!({ "candidates": [] }));
        assert_eq!(lookups.load(Ordering::SeqCst), 0, "no DNS query may leave");
    }

    /// Stops the CLI-spawned daemon even when an assertion fails.
    struct Cli {
        bin: PathBuf,
        daemon: PathBuf,
        portable: tempfile::TempDir,
    }

    impl Cli {
        fn run(&self, args: &[&str]) -> std::process::Output {
            Command::new(&self.bin)
                .env("DOWNDECK_DAEMON_BIN", &self.daemon)
                .arg("--portable")
                .arg(self.portable.path())
                .args(args)
                .output()
                .unwrap()
        }

        fn ok(&self, args: &[&str]) -> Vec<u8> {
            let out = self.run(args);
            assert!(
                out.status.success(),
                "downdeck {args:?}: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout
        }
    }

    impl Drop for Cli {
        fn drop(&mut self) {
            let _ = self.run(&["daemon", "stop"]);
        }
    }

    /// The shipped path end to end: real `downdeck`, real `downdeck-daemon` (which must find the host
    /// binary next to itself), real sandbox. `cdn.example.test` never resolves, so the plugin's
    /// one fetch fails and it reports no candidates.
    #[test]
    fn cli_installs_enables_and_runs_the_example_extractor() {
        let daemon = PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon"));
        let dir = daemon.parent().unwrap();
        assert_eq!(
            host_binary().parent().unwrap(),
            dir,
            "the daemon looks for the host binary next to itself"
        );
        let bin = dir.join(if cfg!(windows) {
            "downdeck.exe"
        } else {
            "downdeck"
        });
        assert!(bin.is_file(), "run `cargo build -p dm-cli` first");
        let cli = Cli {
            bin,
            daemon,
            portable: tempfile::tempdir().unwrap(),
        };
        let package = example("example-extractor");
        let package = package.to_str().unwrap();

        cli.ok(&["plugin", "install", package, "--yes"]);
        cli.ok(&["plugin", "disable", "example-extractor"]);
        let url = "https://cdn.example.test/";
        let refused = cli.run(&["plugin", "extract", "example-extractor", url]);
        assert!(!refused.status.success(), "a disabled plugin must not run");
        cli.ok(&["plugin", "enable", "example-extractor"]);

        let out = cli.ok(&["--json", "plugin", "extract", "example-extractor", url]);
        let out: PluginExtractResponse = serde_json::from_slice(&out).unwrap();
        assert_eq!(out.plugin_id, "example-extractor");
        assert_eq!(out.output, serde_json::json!({ "candidates": [] }));
        assert_eq!(out.http_calls, 1);
    }
}
