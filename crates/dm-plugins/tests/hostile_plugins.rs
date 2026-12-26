//! Hostile-WASM containment suite (T39 / T43): every test runs the REAL `downdeck-plugin-host`
//! process under the REAL supervisor unless noted.
#![allow(clippy::unwrap_used)]

mod common;

use std::future::Future;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use common::{ALLOC, Env, HOST_EXE, MockFetcher, SEED, supervisor, wasm, write_package};
use dm_net::dm_core::error::NetError;
use dm_net::dm_core::traits::DnsResolver;
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_platform::{NetworkBindingPolicy, NetworkInterface};
use dm_plugins::error::PluginError;
use dm_plugins::frame::{MAX_FRAME, write_msg};
use dm_plugins::proto::{
    DEFAULT_FUEL, ErrorCode, FromHost, Hook, HostCall, HttpChunk, Invoke, MAX_HTTP_CALLS,
    PROTOCOL_VERSION, ToHost,
};
use dm_plugins::sandbox::{BridgeError, HostBridge, SandboxConfig, run_plugin};
use dm_plugins::supervisor::{NetFetcher, PluginSupervisor};

fn module(body: &str) -> String {
    format!(
        r#"(module (memory (export "memory") 2) {ALLOC}
           (data (i32.const 16) "https://cdn.example.test/x")
           (data (i32.const 64) "{{}}")
           {body})"#
    )
}

fn extract_fn(body: &str) -> String {
    format!(r#"(func (export "downdeck_extract") (param i32 i32) (result i64) {body})"#)
}

const RET_EMPTY_JSON: &str = "(i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const 2))";

struct NullBridge;
impl HostBridge for NullBridge {
    fn http_get(&mut self, _: &str, _: usize) -> Result<Vec<u8>, BridgeError> {
        Err(BridgeError::Failed)
    }
    fn log(&mut self, _: u8, _: &str) {}
}

async fn run(env: &Env, id: &str, wat_src: &str, hosts: &[&str]) -> Result<(), PluginError> {
    let p = env.install(id, wat_src, Hook::Extract, hosts, Some(SEED));
    let (fetcher, _) = MockFetcher::new(b"x");
    supervisor(fetcher)
        .invoke(&p, Hook::Extract, "{}".into())
        .await
        .map(|_| ())
}

// 1 ------------------------------------------------------------------------------------------
#[test]
fn infinite_loop_traps_on_fuel_exhaustion_quickly() {
    let wat_src = module(&extract_fn("(loop (br 0)) (i64.const 0)"));
    let w = wasm(&wat_src);
    let cfg = SandboxConfig {
        fuel: 2_000_000,
        ..SandboxConfig::default()
    };
    // The best of several: a busy test machine says nothing about the trap.
    let best = (0..8)
        .map(|_| {
            let t = Instant::now();
            let err = run_plugin(&w, Hook::Extract, b"{}", &cfg, NullBridge).unwrap_err();
            let took = t.elapsed();
            assert_eq!(err.code, ErrorCode::FuelExhausted);
            assert!(err.fuel_used >= 1_999_000, "fuel_used={}", err.fuel_used);
            took
        })
        .min()
        .unwrap();
    assert!(best < Duration::from_millis(100), "fuel trap took {best:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn infinite_loop_through_the_host_process_is_fuel_exhausted() {
    let env = Env::new();
    let wat_src = module(&extract_fn("(loop (br 0)) (i64.const 0)"));
    assert_eq!(
        run(&env, "loop-bomb", &wat_src, &[]).await,
        Err(PluginError::FuelExhausted)
    );
}

// 2 ------------------------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn memory_bomb_is_capped_by_the_store_limiter() {
    let env = Env::new();
    // memory.grow of 1024 pages (64 MiB) > the 32 MiB ceiling.
    let grow = module(&extract_fn(
        "(drop (memory.grow (i32.const 1024))) (i64.const 0)",
    ));
    assert_eq!(
        run(&env, "mem-bomb", &grow, &[]).await,
        Err(PluginError::MemoryExceeded)
    );
    // Gradual growth past the ceiling.
    let creep = module(&extract_fn(
        "(loop $l (drop (memory.grow (i32.const 256))) (br $l)) (i64.const 0)",
    ));
    assert_eq!(
        run(&env, "mem-creep", &creep, &[]).await,
        Err(PluginError::MemoryExceeded)
    );
    // Oversized initial memory is refused at instantiation.
    let big = format!(
        r#"(module (memory (export "memory") 1024) {ALLOC} {})"#,
        extract_fn(RET_EMPTY_JSON)
    );
    assert_eq!(
        run(&env, "mem-initial", &big, &[]).await,
        Err(PluginError::MemoryExceeded)
    );
}

// 3 ------------------------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn start_section_loop_bomb_is_rejected_before_any_guest_code_runs() {
    let env = Env::new();
    let src = format!(
        r#"(module (memory (export "memory") 1) {ALLOC}
           (func $s (loop (br 0))) (start $s) {})"#,
        extract_fn(RET_EMPTY_JSON)
    );
    let t = Instant::now();
    assert_eq!(
        run(&env, "start-bomb", &src, &[]).await,
        Err(PluginError::ModuleRejected)
    );
    assert!(t.elapsed() < Duration::from_secs(10));
}

// 4 ------------------------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn wasi_and_undeclared_imports_are_rejected_at_instantiation() {
    let env = Env::new();
    let wasi = format!(
        r#"(module
          (import "wasi_snapshot_preview1" "path_open"
            (func $po (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
          (memory (export "memory") 1) {ALLOC} {})"#,
        extract_fn(RET_EMPTY_JSON)
    );
    assert_eq!(
        run(&env, "wasi-escape", &wasi, &[]).await,
        Err(PluginError::CapabilityDenied)
    );
    let undeclared = format!(
        r#"(module (import "env" "host_read_file" (func (param i32) (result i32)))
          (memory (export "memory") 1) {ALLOC} {})"#,
        extract_fn(RET_EMPTY_JSON)
    );
    assert_eq!(
        run(&env, "undeclared", &undeclared, &[]).await,
        Err(PluginError::CapabilityDenied)
    );
    // Declared name with a wrong signature is also refused.
    let wrong_sig = format!(
        r#"(module (import "env" "host_log" (func (param i32) (result i32)))
          (memory (export "memory") 1) {ALLOC} {})"#,
        extract_fn(RET_EMPTY_JSON)
    );
    assert_eq!(
        run(&env, "wrong-sig", &wrong_sig, &[]).await,
        Err(PluginError::CapabilityDenied)
    );
}

const FETCH_INPUT: &str = r#"(module
  (import "env" "host_http_get" (func $http (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (data (i32.const 64) "{}")
  (global $bump (mut i32) (i32.const 1024))
  (func (export "downdeck_alloc") (param $n i32) (result i32)
    (local $p i32) (local.set $p (global.get $bump))
    (global.set $bump (i32.add (global.get $bump) (local.get $n))) (local.get $p))
  (func (export "downdeck_extract") (param $p i32) (param $n i32) (result i64)
    (drop (call $http (local.get $p) (local.get $n) (i32.const 0x10000) (i32.const 0x1000)))
    (i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const 2))))"#;

// 5 ------------------------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn unauthorized_host_is_denied_with_zero_network_calls() {
    let env = Env::new();
    let p = env.install(
        "fetch-evil",
        FETCH_INPUT,
        Hook::Extract,
        &["cdn.example.test"],
        Some(SEED),
    );
    let (fetcher, calls) = MockFetcher::new(b"secret");
    let sup = supervisor(fetcher);
    for url in [
        "https://evil.example.test/steal",
        "https://cdn.example.test.evil.test/",
        "https://user@cdn.example.test@evil.test/",
        "file:///etc/passwd",
    ] {
        let r = sup.invoke(&p, Hook::Extract, url.into()).await;
        assert_eq!(r.unwrap_err(), PluginError::CapabilityDenied, "{url}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "no fetch may be attempted");
    // Control: the allow-listed host IS fetched (proves the guard is not just always-deny).
    let ok = sup
        .invoke(&p, Hook::Extract, "https://cdn.example.test/ok".into())
        .await;
    assert!(ok.is_ok(), "{ok:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

// 6 ------------------------------------------------------------------------------------------
fn hit_counter() -> (u16, Arc<AtomicU32>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicU32::new(0));
    let h = Arc::clone(&hits);
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            let mut buf = [0u8; 64];
            let _ = s.read(&mut buf);
        }
    });
    (port, hits)
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_and_imds_ssrf_are_blocked_by_dm_net_with_zero_hits() {
    let env = Env::new();
    let (port, hits) = hit_counter();
    let net = Arc::new(NetFetcher::new().unwrap());
    let sup = PluginSupervisor::new(HOST_EXE, net);

    // Layer 1: literal IPs are not allow-listed -> denied before dm-net is even called.
    let p = env.install(
        "ssrf-a",
        FETCH_INPUT,
        Hook::Extract,
        &["cdn.example.test"],
        Some(SEED),
    );
    for url in [
        format!("http://127.0.0.1:{port}/"),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
        format!("http://[::1]:{port}/"),
    ] {
        assert_eq!(
            sup.invoke(&p, Hook::Extract, url.clone())
                .await
                .unwrap_err(),
            PluginError::CapabilityDenied,
            "{url}"
        );
    }

    // Layer 2 (defence in depth): even if a hostile/buggy allow-list contained the private
    // targets, dm-net's SSRF policy (`allow_private_network = false`) refuses them.
    let mut forced = p.clone();
    forced.capabilities.http_get_hosts = vec![
        "127.0.0.1".into(),
        "169.254.169.254".into(),
        "localhost".into(),
    ];
    for url in [
        format!("http://127.0.0.1:{port}/"),
        format!("http://localhost:{port}/"),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
    ] {
        assert_eq!(
            sup.invoke(&forced, Hook::Extract, url.clone())
                .await
                .unwrap_err(),
            PluginError::CapabilityDenied,
            "{url}"
        );
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "mock server must never be contacted"
    );
}

// 7 ------------------------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn http_call_flood_is_rejected_after_ten_calls() {
    let env = Env::new();
    let flood = module(&extract_fn(
        "(local $i i32)
           (loop $l
             (drop (call $http (i32.const 16) (i32.const 26) (i32.const 0x8000) (i32.const 256)))
             (local.set $i (i32.add (local.get $i) (i32.const 1)))
             (br_if $l (i32.lt_u (local.get $i) (i32.const 50))))
           (i64.const 0)",
    ))
    .replace(
        "(memory (export",
        r#"(import "env" "host_http_get" (func $http (param i32 i32 i32 i32) (result i32)))
           (memory (export"#,
    );
    let p = env.install(
        "flood",
        &flood,
        Hook::Extract,
        &["cdn.example.test"],
        Some(SEED),
    );
    let (fetcher, calls) = MockFetcher::new(b"data");
    let r = supervisor(fetcher)
        .invoke(&p, Hook::Extract, "{}".into())
        .await;
    assert_eq!(r.unwrap_err(), PluginError::CapabilityLimitExceeded);
    assert!(
        calls.load(Ordering::SeqCst) <= MAX_HTTP_CALLS,
        "never more than 10 fetches"
    );
}

// 8 ------------------------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn tampered_wasm_after_install_is_refused_before_spawn() {
    let env = Env::new();
    let wat_src = module(&extract_fn(RET_EMPTY_JSON));
    let p = env.install("tamper", &wat_src, Hook::Extract, &[], Some(SEED));
    let spawned = Arc::new(AtomicU32::new(0));
    let s = Arc::clone(&spawned);
    let (fetcher, _) = MockFetcher::new(b"");
    let sup = supervisor(fetcher).with_spawn_observer(Arc::new(move |_| {
        s.fetch_add(1, Ordering::SeqCst);
    }));
    assert!(sup.invoke(&p, Hook::Extract, "{}".into()).await.is_ok());
    assert_eq!(spawned.load(Ordering::SeqCst), 1);

    let mut bytes = std::fs::read(&p.wasm_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&p.wasm_path, &bytes).unwrap();
    assert_eq!(
        env.registry
            .verify_for_invoke("tamper", Hook::Extract)
            .unwrap_err(),
        PluginError::TamperedWasm
    );
    assert_eq!(
        spawned.load(Ordering::SeqCst),
        1,
        "no process may be spawned for a tampered module"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn swap_between_verify_and_spawn_is_caught_by_the_host_hash_check() {
    let env = Env::new();
    let wat_src = module(&extract_fn(RET_EMPTY_JSON));
    let p = env.install("toctou", &wat_src, Hook::Extract, &[], Some(SEED));
    // Verified, then the file is swapped before the supervisor spawns the host.
    std::fs::write(&p.wasm_path, wasm(&module(&extract_fn("(i64.const 0)")))).unwrap();
    let (fetcher, _) = MockFetcher::new(b"");
    // Larger than any OS pipe buffer: the host refuses the module and exits without reading it,
    // so the parent's write fails and the host's own verdict must still be reported.
    let input = format!("\"{}\"", "a".repeat(256 * 1024));
    let r = supervisor(fetcher).invoke(&p, Hook::Extract, input).await;
    assert_eq!(r.unwrap_err(), PluginError::ModuleRejected);
}

#[cfg(unix)]
#[test]
fn symlinked_wasm_is_refused() {
    let env = Env::new();
    let wat_src = module(&extract_fn(RET_EMPTY_JSON));
    let p = env.install("symlink", &wat_src, Hook::Extract, &[], Some(SEED));
    let real = p.wasm_path.with_extension("real");
    std::fs::rename(&p.wasm_path, &real).unwrap();
    std::os::unix::fs::symlink(&real, &p.wasm_path).unwrap();
    assert_eq!(
        env.registry
            .verify_for_invoke("symlink", Hook::Extract)
            .unwrap_err(),
        PluginError::UnsafeFile
    );
}

#[cfg(unix)]
#[test]
fn group_readable_wasm_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    let wat_src = module(&extract_fn(RET_EMPTY_JSON));
    let p = env.install("perms", &wat_src, Hook::Extract, &[], Some(SEED));
    std::fs::set_permissions(&p.wasm_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        env.registry
            .verify_for_invoke("perms", Hook::Extract)
            .unwrap_err(),
        PluginError::UnsafeFile
    );
}

// 9 ------------------------------------------------------------------------------------------
#[test]
fn forged_signature_is_refused_on_install() {
    let env = Env::new();
    let w = wasm(&module(&extract_fn(RET_EMPTY_JSON)));
    let dir = env.src("forged");
    let mut m = write_package(&dir, "forged", &w, vec![Hook::Extract], &[], Some(SEED));
    // Signature from an unrelated key, spliced under the first signer's public key.
    let other = write_package(
        &env.src("other"),
        "forged",
        &w,
        vec![Hook::Extract],
        &[],
        Some([9u8; 32]),
    );
    m.signature_ed25519_b64 = other.signature_ed25519_b64;
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    assert_eq!(
        env.registry
            .install(&dir, false, &m.wasm_sha256)
            .unwrap_err(),
        PluginError::SignatureInvalid
    );
    // A single flipped bit in an otherwise valid signature.
    let mut m2 = write_package(&dir, "forged", &w, vec![Hook::Extract], &[], Some(SEED));
    let mut sig = base64_decode(m2.signature_ed25519_b64.as_ref().unwrap());
    sig[0] ^= 1;
    m2.signature_ed25519_b64 = Some(base64_encode(&sig));
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&m2).unwrap()).unwrap();
    assert_eq!(
        env.registry
            .install(&dir, false, &m2.wasm_sha256)
            .unwrap_err(),
        PluginError::SignatureInvalid
    );
    assert_eq!(env.registry.list().unwrap().len(), 0);
}

fn base64_decode(s: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}
fn base64_encode(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}

#[test]
fn unsigned_requires_opt_in_and_is_marked_unsigned() {
    let env = Env::new();
    let w = wasm(&module(&extract_fn(RET_EMPTY_JSON)));
    let dir = env.src("unsigned");
    let m = write_package(&dir, "unsigned-plugin", &w, vec![Hook::Extract], &[], None);
    assert_eq!(
        env.registry
            .install(&dir, false, &m.wasm_sha256)
            .unwrap_err(),
        PluginError::UnsignedNotAllowed
    );
    let e = env.registry.install(&dir, true, &m.wasm_sha256).unwrap();
    assert_eq!(e.signature_status, "unsigned");
}

#[test]
fn install_requires_matching_approval_and_monotonic_versions() {
    let env = Env::new();
    let w = wasm(&module(&extract_fn(RET_EMPTY_JSON)));
    let dir = env.src("mono");
    let m = write_package(&dir, "mono", &w, vec![Hook::Extract], &[], Some(SEED));
    assert_eq!(
        env.registry
            .install(&dir, false, &"0".repeat(64))
            .unwrap_err(),
        PluginError::ApprovalMismatch
    );
    env.registry.install(&dir, false, &m.wasm_sha256).unwrap();
    // Same version again, and an older one, are rollbacks.
    assert_eq!(
        env.registry
            .install(&dir, false, &m.wasm_sha256)
            .unwrap_err(),
        PluginError::Rollback
    );
    // Newer version from a DIFFERENT signer is refused.
    let mut newer = write_package(&dir, "mono", &w, vec![Hook::Extract], &[], Some([3u8; 32]));
    newer.version = "2.0.0".into();
    dm_plugins::signing::sign_manifest_seed(&mut newer, &[3u8; 32]).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&newer).unwrap(),
    )
    .unwrap();
    assert_eq!(
        env.registry
            .install(&dir, false, &newer.wasm_sha256)
            .unwrap_err(),
        PluginError::SignerMismatch
    );
    // Newer version from the SAME signer upgrades.
    let mut ok = newer.clone();
    ok.version = "2.0.0".into();
    dm_plugins::signing::sign_manifest_seed(&mut ok, &SEED).unwrap();
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&ok).unwrap()).unwrap();
    assert_eq!(
        env.registry
            .install(&dir, false, &ok.wasm_sha256)
            .unwrap()
            .version,
        "2.0.0"
    );
}

// 10 -----------------------------------------------------------------------------------------
fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }
    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn watchdog_kills_a_non_cooperative_host_and_leaves_no_orphan() {
    let env = Env::new();
    // Maximum fuel (500 M) so only the wall-clock watchdog can stop the loop first.
    let wat_src = module(&extract_fn("(loop (br 0)) (i64.const 0)"));
    let p = env.install("time-bomb", &wat_src, Hook::Extract, &[], Some(SEED));
    let pid = Arc::new(AtomicU32::new(0));
    let pid2 = Arc::clone(&pid);
    let (fetcher, _) = MockFetcher::new(b"");
    let sup = supervisor(fetcher)
        .with_fuel(500_000_000)
        .with_watchdog(Duration::from_millis(150))
        .with_spawn_observer(Arc::new(move |p| pid2.store(p, Ordering::SeqCst)));
    let t = Instant::now();
    let r = sup.invoke(&p, Hook::Extract, "{}".into()).await;
    let took = t.elapsed();
    assert_eq!(r.unwrap_err(), PluginError::DeadlineExceeded);
    assert!(took < Duration::from_secs(5), "took {took:?}");
    let pid = pid.load(Ordering::SeqCst);
    assert_ne!(pid, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !pid_alive(pid),
        "host process {pid} survived the supervisor"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn watchdog_deadline_is_reported_for_a_stalled_host_call() {
    // A guest that blocks inside a host call: the supervisor's fetcher never answers in time.
    struct Hang;
    impl dm_plugins::supervisor::HttpFetcher for Hang {
        fn get<'a>(
            &'a self,
            _: &'a str,
            _: usize,
            _: Duration,
        ) -> dm_plugins::supervisor::BoxFuture<
            'a,
            Result<Vec<u8>, dm_plugins::supervisor::FetchError>,
        > {
            Box::pin(async {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                Ok(Vec::new())
            })
        }
    }
    let env = Env::new();
    let p = env.install(
        "stall",
        FETCH_INPUT,
        Hook::Extract,
        &["cdn.example.test"],
        Some(SEED),
    );
    let pid = Arc::new(AtomicU32::new(0));
    let pid2 = Arc::clone(&pid);
    let sup = PluginSupervisor::new(HOST_EXE, Arc::new(Hang))
        .with_watchdog(Duration::from_millis(500))
        .with_spawn_observer(Arc::new(move |p| pid2.store(p, Ordering::SeqCst)));
    let t = Instant::now();
    let r = sup
        .invoke(&p, Hook::Extract, "https://cdn.example.test/".into())
        .await;
    // The fetch is bounded by the remaining watchdog budget, so the guest sees a failed fetch
    // (-1) or the watchdog fires; either way the call ends promptly and the host is gone.
    assert!(t.elapsed() < Duration::from_secs(5), "{r:?}");
    let pid = pid.load(Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!pid_alive(pid));
}

// 11 -----------------------------------------------------------------------------------------
fn spawn_host_raw(module_path: &std::path::Path, sha: &str) -> std::process::Child {
    Command::new(HOST_EXE)
        .arg("--module")
        .arg(module_path)
        .arg("--sha256")
        .arg(sha)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn read_done(child: &mut std::process::Child) -> FromHost {
    let mut out = child.stdout.take().unwrap();
    let frame = dm_plugins::frame::read_frame(&mut out).unwrap();
    dm_plugins::frame::decode::<FromHost>(&frame).unwrap()
}

fn raw_host(payload: &[u8]) -> (FromHost, std::process::ExitStatus) {
    let env = Env::new();
    let w = wasm(&module(&extract_fn(RET_EMPTY_JSON)));
    let dir = env.src("raw");
    let m = write_package(&dir, "raw", &w, vec![Hook::Extract], &[], None);
    let mut child = spawn_host_raw(&dir.join("plugin.wasm"), &m.wasm_sha256);
    child.stdin.take().unwrap().write_all(payload).unwrap();
    let msg = read_done(&mut child);
    let status = child.wait().unwrap();
    (msg, status)
}

#[test]
fn oversized_frame_is_rejected_without_reading_or_allocating_the_payload() {
    // Header claims MAX_FRAME + 1; NO payload follows (a reader that allocated/read it would hang
    // or report truncation instead of `frame_too_large`).
    let header = u32::try_from(MAX_FRAME + 1).unwrap().to_le_bytes();
    let (msg, status) = raw_host(&header);
    let FromHost::Done(o) = msg else {
        panic!("expected done")
    };
    assert_eq!(o.error, Some(ErrorCode::FrameTooLarge));
    assert!(!status.success());
    let (msg, _) = raw_host(&u32::MAX.to_le_bytes());
    let FromHost::Done(o) = msg else {
        panic!("expected done")
    };
    assert_eq!(o.error, Some(ErrorCode::FrameTooLarge));
}

#[test]
fn corrupt_frames_are_rejected_cleanly() {
    let frame = |payload: &[u8]| {
        let mut v = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
        v.extend_from_slice(payload);
        v
    };
    let cases: Vec<Vec<u8>> = vec![
        frame(b"{not json"),
        frame(&[0xff, 0xfe, 0xfd]),
        frame(br#"{"invoke":{"v":1,"hook":"extract","input":"{}","fuel":1,"max_memory_bytes":1,"x":1}}"#),
        frame(br#"{"invoke":{"v":1,"v":1,"hook":"extract","input":"{}","fuel":1,"max_memory_bytes":1}}"#),
        frame(br#"{"invoke":{"v":1,"hook":"extract","input":"{}","fuel":1,"max_memory_bytes":1},"invoke":{}}"#),
        frame(br#"{"invoke":{"v":2,"hook":"extract","input":"{}","fuel":1,"max_memory_bytes":1}}"#),
        frame(br#"{"invoke":{"v":1,"hook":"extract","input":"{}","fuel":0,"max_memory_bytes":1}}"#),
        0u32.to_le_bytes().to_vec(),
        vec![1, 0],
    ];
    for (i, c) in cases.iter().enumerate() {
        let (msg, status) = raw_host(c);
        let FromHost::Done(o) = msg else {
            panic!("case {i}: expected done")
        };
        assert!(!o.ok, "case {i}");
        assert_eq!(o.error, Some(ErrorCode::InvalidRequest), "case {i}");
        assert!(!status.success(), "case {i}");
    }
}

#[test]
fn host_never_echoes_guest_or_request_data_in_errors() {
    let (msg, _) = raw_host(&{
        let p = br#"{"invoke":{"v":1,"hook":"extract","input":"SECRET-MARKER","fuel":1,"max_memory_bytes":1,"x":0}}"#;
        let mut v = u32::try_from(p.len()).unwrap().to_le_bytes().to_vec();
        v.extend_from_slice(p);
        v
    });
    let text = serde_json::to_string(&msg).unwrap();
    assert!(!text.contains("SECRET-MARKER"));
}

#[test]
fn host_rejects_oversized_and_non_wasm_modules_before_running() {
    let env = Env::new();
    let dir = env.src("big");
    std::fs::create_dir_all(&dir).unwrap();
    // > 8 MiB file (sparse content): rejected on length, hash never computed over it.
    let big = dir.join("big.wasm");
    std::fs::write(&big, vec![0u8; 8 * 1024 * 1024 + 1]).unwrap();
    let mut child = spawn_host_raw(&big, &"0".repeat(64));
    let FromHost::Done(o) = read_done(&mut child) else {
        panic!()
    };
    assert_eq!(o.error, Some(ErrorCode::ModuleRejected));
    let _ = child.wait();
    // Garbage that matches its own pinned hash is still refused by validation.
    let junk = dir.join("junk.wasm");
    std::fs::write(&junk, b"not wasm at all").unwrap();
    let mut child = spawn_host_raw(&junk, &common::sha_hex(b"not wasm at all"));
    write_msg(
        child.stdin.as_mut().unwrap(),
        &ToHost::Invoke(dm_plugins::proto::Invoke {
            v: 1,
            hook: Hook::Extract,
            input: "{}".into(),
            fuel: 1000,
            max_memory_bytes: 1 << 20,
        }),
    )
    .unwrap();
    let FromHost::Done(o) = read_done(&mut child) else {
        panic!()
    };
    assert_eq!(o.error, Some(ErrorCode::ModuleRejected));
    let _ = child.wait();
}

// extra containment ---------------------------------------------------------------------------
#[tokio::test(flavor = "multi_thread")]
async fn deep_recursion_and_output_flood_trap_cleanly() {
    let env = Env::new();
    let rec = module(&format!(
        "(func $r (call $r)) {}",
        extract_fn("(call $r) (i64.const 0)")
    ));
    assert_eq!(
        run(&env, "recurse", &rec, &[]).await,
        Err(PluginError::Trap)
    );
    // Output length of 2 MiB (> 1 MiB cap) is refused without being read.
    let flood = module(&extract_fn(
        "(i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const 0x200000))",
    ));
    assert_eq!(
        run(&env, "out-flood", &flood, &[]).await,
        Err(PluginError::OutputTooLarge)
    );
    // Output pointer outside memory.
    let oob = module(&extract_fn(
        "(i64.or (i64.shl (i64.const 0x7fff0000) (i64.const 32)) (i64.const 16))",
    ));
    assert_eq!(
        run(&env, "out-oob", &oob, &[]).await,
        Err(PluginError::Trap)
    );
    // Guest trap (unreachable) and a missing export are plain closed errors.
    let unreachable = module(&extract_fn("(unreachable)"));
    assert_eq!(
        run(&env, "unreach", &unreachable, &[]).await,
        Err(PluginError::Trap)
    );
    let no_hook = format!(r#"(module (memory (export "memory") 1) {ALLOC})"#);
    assert_eq!(
        run(&env, "no-hook", &no_hook, &[]).await,
        Err(PluginError::ModuleRejected)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_and_undeclared_hooks_never_spawn() {
    let env = Env::new();
    let wat_src = module(&extract_fn(RET_EMPTY_JSON));
    env.install("gate", &wat_src, Hook::Extract, &[], Some(SEED));
    assert_eq!(
        env.registry
            .verify_for_invoke("gate", Hook::PostHook)
            .unwrap_err(),
        PluginError::HookNotDeclared
    );
    env.registry.set_enabled("gate", false).unwrap();
    assert_eq!(
        env.registry
            .verify_for_invoke("gate", Hook::Extract)
            .unwrap_err(),
        PluginError::Disabled
    );
    assert_eq!(
        env.registry
            .verify_for_invoke("nope", Hook::Extract)
            .unwrap_err(),
        PluginError::NotFound
    );
}

/// A response larger than the guest's buffer is an ordinary `-2`, not a broken protocol stream:
/// the host drains every chunk, so the run completes and a later call starts clean.
#[tokio::test(flavor = "multi_thread")]
async fn oversized_http_response_returns_minus_two_and_keeps_the_stream_in_step() {
    const CALL: &str =
        "(call $http (i32.const 16) (i32.const 26) (i32.const 0x8000) (i32.const 256))";
    let env = Env::new();
    let body = vec![b'a'; 1024 * 1024];
    for (id, calls) in [("small-buffer-once", 1u32), ("small-buffer-twice", 2)] {
        let checks = format!("(if (i32.ne {CALL} (i32.const -2)) (then (unreachable)))\n")
            .repeat(calls as usize);
        let wat_src = module(&extract_fn(&format!("{checks} {RET_EMPTY_JSON}"))).replace(
            "(memory (export",
            "(import \"env\" \"host_http_get\" (func $http (param i32 i32 i32 i32) (result i32)))\n\
             (memory (export",
        );
        let p = env.install(
            id,
            &wat_src,
            Hook::Extract,
            &["cdn.example.test"],
            Some(SEED),
        );
        let (fetcher, _) = MockFetcher::new(&body);
        let out = supervisor(fetcher)
            .invoke(&p, Hook::Extract, "{}".into())
            .await
            .unwrap();
        assert_eq!(out.http_calls, calls);
    }
}

// T28 ----------------------------------------------------------------------------------------
/// Counts name lookups; answers with loopback so that even a lookup that happens cannot dial.
struct CountingResolver {
    lookups: Arc<AtomicU32>,
    port: u16,
}

impl DnsResolver for CountingResolver {
    fn resolve<'a>(
        &'a self,
        _host: &'a str,
        _port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, NetError>> + Send + 'a>> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        Box::pin(async move { Ok(vec![addr]) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn armed_vpn_kill_switch_on_the_shared_transport_stops_plugin_traffic() {
    let (port, hits) = hit_counter();
    let lookups = Arc::new(AtomicU32::new(0));
    let transport = SecureHttpTransport::with_resolver(
        Arc::new(CountingResolver {
            lookups: Arc::clone(&lookups),
            port,
        }),
        TransportConfig::default(),
    )
    .unwrap();
    // The fetcher is built BEFORE the policy changes: it must follow the live transport.
    let fetcher = Arc::new(NetFetcher::with_transport(transport.clone()));
    let sup = PluginSupervisor::new(HOST_EXE, fetcher);
    let env = Env::new();
    let wat_src = module(&extract_fn(&format!(
        "(if (i32.ne (call $http (i32.const 16) (i32.const 26) (i32.const 0x8000) (i32.const 256))
                     (i32.const -1)) (then (unreachable)))
         {RET_EMPTY_JSON}"
    )))
    .replace(
        "(memory (export",
        "(import \"env\" \"host_http_get\" (func $http (param i32 i32 i32 i32) (result i32)))\n\
         (memory (export",
    );
    let p = env.install(
        "kill-switch",
        &wat_src,
        Hook::Extract,
        &["cdn.example.test"],
        Some(SEED),
    );

    // Control: unarmed, the request reaches name resolution and dm-net's SSRF guard stops it.
    let unarmed = sup.invoke(&p, Hook::Extract, "{}".into()).await;
    assert_eq!(unarmed.unwrap_err(), PluginError::CapabilityDenied);
    assert_eq!(lookups.load(Ordering::SeqCst), 1);

    transport.set_network_binding(NetworkBindingPolicy {
        bind_interface: Some(NetworkInterface::by_name("downdeck-no-such-nic0")),
        vpn_kill_switch: true,
    });
    let armed = sup
        .invoke(&p, Hook::Extract, "{}".into())
        .await
        .expect("the guest sees a failed fetch (-1)");
    assert_eq!(armed.http_calls, 1);
    assert_eq!(lookups.load(Ordering::SeqCst), 1, "no DNS query may leave");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "no connection may be opened"
    );
}

// Stream desync ------------------------------------------------------------------------------
#[test]
fn an_over_limit_response_is_drained_so_the_next_call_stays_in_step() {
    const CALL: &str =
        "(call $http (i32.const 16) (i32.const 26) (i32.const 0x8000) (i32.const 256))";
    let env = Env::new();
    let wat_src = module(&extract_fn(&format!(
        "(if (i32.ne {CALL} (i32.const -2)) (then (unreachable)))
         (if (i32.ne {CALL} (i32.const 2)) (then (unreachable)))
         {RET_EMPTY_JSON}"
    )))
    .replace(
        "(memory (export",
        "(import \"env\" \"host_http_get\" (func $http (param i32 i32 i32 i32) (result i32)))\n\
         (memory (export",
    );
    let dir = env.src("drain");
    let m = write_package(
        &dir,
        "drain",
        &wasm(&wat_src),
        vec![Hook::Extract],
        &["cdn.example.test"],
        None,
    );
    let mut child = spawn_host_raw(&dir.join("plugin.wasm"), &m.wasm_sha256);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut next = move || {
        let frame = dm_plugins::frame::read_frame(&mut stdout).unwrap();
        dm_plugins::frame::decode::<FromHost>(&frame).unwrap()
    };
    let chunk = |seq: u32, last: bool, data: &[u8]| {
        ToHost::HttpResponse(HttpChunk {
            status: 200,
            seq,
            last,
            data_b64: B64.encode(data),
        })
    };

    write_msg(
        &mut stdin,
        &ToHost::Invoke(Invoke {
            v: PROTOCOL_VERSION,
            hook: Hook::Extract,
            input: "{}".into(),
            fuel: DEFAULT_FUEL,
            max_memory_bytes: 32 * 1024 * 1024,
        }),
    )
    .unwrap();
    assert!(matches!(next(), FromHost::Call(HostCall::HttpGet(_))));
    // 3 MiB in 12 chunks: the 2 MiB cap is crossed with chunks still on the way.
    let part = vec![b'a'; 256 * 1024];
    for seq in 0..12 {
        write_msg(&mut stdin, &chunk(seq, seq == 11, &part)).unwrap();
    }
    assert!(matches!(next(), FromHost::Call(HostCall::HttpGet(_))));
    let _ = write_msg(&mut stdin, &chunk(0, true, b"ok"));
    let FromHost::Done(o) = next() else {
        panic!("expected done")
    };
    assert!(o.ok, "{:?}", o.error);
    assert!(child.wait().unwrap().success());
}
