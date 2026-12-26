//! Real-process integration tests pairing the real `downdeck-native-host` binary with a real
//! `downdeck-daemon` binary inside an isolated portable temp directory.
//!
//! Covers:
//! - offline `hello` -> `start_daemon` (via verified `downdeck-native-host.json`) -> `online` (portable)
//! - `status`, `pause_all`, `resume_all`, `subscribe` -> `daemon_state: online`
//! - SSRF boundary enforced live across browser host -> daemon (`127.0.0.1` -> `SsrfBlocked`)
//! - killed daemon -> `daemon_state: offline` event and `daemon_offline` RPC error (no path/token leaks)
//! - wrong argv -> exit 3 with zero stdout bytes
//! - oversize frame with stdin kept open -> single `frame_too_large` frame + exit 4 (no shutdown hang)
//! - clean stdin EOF -> exit 0

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(any(debug_assertions, feature = "dev-extension-ids"))]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use dm_native_host::ids::DEV_EXTENSION_IDS;
use dm_native_host::session::START_DAEMON_POLL_LIMIT;
use dm_platform::resolve_app_dirs;
use tempfile::TempDir;

/// How long the first start of a freshly copied daemon can take. The virus scanner of Windows looks
/// at it first.
const FIRST_START: Duration = Duration::from_secs(60);

fn dev_origin() -> String {
    format!("chrome-extension://{}/", DEV_EXTENSION_IDS[0])
}

fn frame(payload: &str) -> Vec<u8> {
    let mut v = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
    v.extend_from_slice(payload.as_bytes());
    v
}

fn read_frame(reader: &mut impl Read) -> serde_json::Value {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).expect("read frame length");
    let len = u32::from_le_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).expect("read frame body");
    serde_json::from_slice(&body).expect("stdout frame must be valid JSON")
}

fn daemon_binary_path() -> Option<PathBuf> {
    let host_exe = PathBuf::from(env!("CARGO_BIN_EXE_downdeck-native-host"));
    let dir = host_exe.parent()?;
    let name = if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    };
    let candidate = dir.join(name);
    candidate.is_file().then_some(candidate)
}

fn kill_daemon_if_running(root: &TempDir) {
    let Ok(dirs) = resolve_app_dirs(Some(root.path()), None) else {
        return;
    };
    let Ok(client) = dm_ipc::IpcClient::from_app_dirs(&dirs) else {
        return;
    };
    if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
    {
        let _ =
            rt.block_on(client.shutdown(dm_protocol::v1::ShutdownRequest { timeout_ms: 2_000 }));
    }
}

struct HostProc {
    child: Child,
}

impl Drop for HostProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn real_host_and_real_daemon_lifecycle_ssrf_and_kill_recovery() {
    let Some(daemon_src) = daemon_binary_path() else {
        // Ensure `cargo build --locked -p dm-daemon` runs before this integration test when invoked standalone.
        panic!(
            "missing downdeck-daemon binary next to downdeck-native-host; run `cargo build --locked -p dm-daemon` first"
        );
    };

    let root = TempDir::new().expect("tempdir");
    // Copy host + daemon into portable root with `.portable` marker and verified side-config.
    let host_name = if cfg!(windows) {
        "downdeck-native-host.exe"
    } else {
        "downdeck-native-host"
    };
    let daemon_name = if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    };
    let host_dst = root.path().join(host_name);
    let daemon_dst = root.path().join(daemon_name);
    std::fs::copy(env!("CARGO_BIN_EXE_downdeck-native-host"), &host_dst).expect("copy host");
    std::fs::copy(&daemon_src, &daemon_dst).expect("copy daemon");
    std::fs::write(root.path().join(".portable"), b"").expect("portable marker");
    let side_cfg = serde_json::json!({
        "schema": 1,
        "daemon_exe": daemon_dst,
    });
    let side_cfg_path = root.path().join("downdeck-native-host.json");
    std::fs::write(&side_cfg_path, side_cfg.to_string()).expect("write side config");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&host_dst, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&daemon_dst, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&side_cfg_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    let mut proc = HostProc {
        child: Command::new(&host_dst)
            .arg(dev_origin())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn copied host"),
    };
    let mut stdin = proc.child.stdin.take().unwrap();
    let mut stdout = proc.child.stdout.take().unwrap();

    // 1. Offline hello must report offline without spawning or leaking paths/tokens.
    stdin
        .write_all(&frame(
            r#"{"v":1,"rid":1,"op":"hello","client":{"kind":"chrome","ext_version":"0.1.0"}}"#,
        ))
        .unwrap();
    let hello_off = read_frame(&mut stdout);
    assert_eq!(hello_off["ok"], true);
    assert_eq!(hello_off["daemon"]["state"], "offline");
    let raw_off = hello_off.to_string();
    assert!(!raw_off.contains("token") && !raw_off.contains("pipe"));

    // 2. `start_daemon` launches real `downdeck-daemon` in portable mode and adopts it.
    let asked = Instant::now();
    stdin
        .write_all(&frame(r#"{"v":1,"rid":2,"op":"start_daemon"}"#))
        .unwrap();
    let started = read_frame(&mut stdout);
    assert_eq!(started["ok"], true, "{started}");
    // A busy computer can need longer for the first start of a new program than the host waits.
    assert!(
        started["state"] == "online" || asked.elapsed() >= START_DAEMON_POLL_LIMIT,
        "{started} after {:?}",
        asked.elapsed()
    );

    // 3. Online `hello` reports `portable: true`.
    let hello_on = loop {
        stdin
            .write_all(&frame(
                r#"{"v":1,"rid":3,"op":"hello","client":{"kind":"chrome","ext_version":"0.1.0"}}"#,
            ))
            .unwrap();
        let hello = read_frame(&mut stdout);
        if hello["daemon"]["state"] == "online" {
            break hello;
        }
        assert!(asked.elapsed() < FIRST_START, "{hello}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(hello_on["daemon"]["portable"], true);

    // 4. `status`, `pause_all`, `resume_all`.
    stdin
        .write_all(&frame(r#"{"v":1,"rid":4,"op":"status"}"#))
        .unwrap();
    let status = read_frame(&mut stdout);
    assert_eq!(status["ok"], true, "{status}");
    assert!(status["max_concurrent"].as_u64().unwrap() >= 1);

    stdin
        .write_all(&frame(r#"{"v":1,"rid":5,"op":"pause_all"}"#))
        .unwrap();
    assert_eq!(read_frame(&mut stdout)["ok"], true);
    stdin
        .write_all(&frame(r#"{"v":1,"rid":6,"op":"resume_all"}"#))
        .unwrap();
    assert_eq!(read_frame(&mut stdout)["ok"], true);

    // 5. Real SSRF defense: host ALWAYS forces `allow_private_network: false`.
    stdin
        .write_all(&frame(
            r#"{"v":1,"rid":7,"op":"enqueue","source":"linkgrabber","items":[{"url":"http://127.0.0.1:9/secret.bin","consent":{"cookies":false,"authorization":false}}]}"#,
        ))
        .unwrap();
    let enq = read_frame(&mut stdout);
    assert_eq!(enq["ok"], true, "{enq}");
    assert_eq!(enq["accepted"].as_array().unwrap().len(), 0);
    assert_eq!(enq["rejected"].as_array().unwrap().len(), 1);

    // 5b. The stream calls reach the real daemon, which refuses the private address.
    for (rid, op) in [(71, "inspect_stream"), (72, "enqueue_stream")] {
        stdin
            .write_all(&frame(&format!(
                r#"{{"v":1,"rid":{rid},"op":"{op}","url":"http://127.0.0.1:9/a.m3u8","consent":{{"cookies":false,"authorization":false}}}}"#
            )))
            .unwrap();
        let refused = read_frame(&mut stdout);
        assert_eq!(refused["rid"], rid, "{refused}");
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["error"]["daemon_code"], "SsrfBlocked", "{refused}");
    }

    // 6. Subscribe receives `daemon_state: online`.
    stdin
        .write_all(&frame(r#"{"v":1,"rid":8,"op":"subscribe"}"#))
        .unwrap();
    let sub_ack = read_frame(&mut stdout);
    assert_eq!(sub_ack["ok"], true);
    let ds_on = read_frame(&mut stdout);
    assert_eq!(ds_on["event"], "daemon_state");
    assert_eq!(ds_on["state"], "online");

    // 7. Shut down the real daemon -> event bridge reports offline & status reports daemon_offline.
    kill_daemon_if_running(&root);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_offline_evt = false;
    while Instant::now() < deadline {
        let evt = read_frame(&mut stdout);
        if evt["event"] == "daemon_state" && evt["state"] == "offline" {
            saw_offline_evt = true;
            break;
        }
    }
    assert!(
        saw_offline_evt,
        "expected daemon_state: offline after daemon exit"
    );

    stdin
        .write_all(&frame(r#"{"v":1,"rid":9,"op":"status"}"#))
        .unwrap();
    let status_off = read_frame(&mut stdout);
    assert_eq!(status_off["ok"], false);
    assert_eq!(status_off["error"]["code"], "daemon_offline");
    let raw_err = status_off.to_string();
    assert!(
        !raw_err.contains(&root.path().to_string_lossy().to_string()),
        "error frame leaked portable root path: {raw_err}"
    );

    // 8. Clean stdin EOF exits 0.
    drop(stdin);
    let exit = proc.child.wait().expect("wait host");
    assert!(exit.success(), "expected exit 0, got {exit:?}");
}

#[test]
fn direct_launch_daemon_next_to_portable_marker_activates_portable_mode() {
    let Some(daemon_src) = daemon_binary_path() else {
        panic!("missing downdeck-daemon binary next to downdeck-native-host");
    };
    let root = TempDir::new().expect("tempdir");
    let daemon_name = if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    };
    let daemon_dst = root.path().join(daemon_name);
    std::fs::copy(&daemon_src, &daemon_dst).expect("copy daemon");
    std::fs::write(root.path().join(".portable"), b"").expect("portable marker");
    let mut child = Command::new(&daemon_dst)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn direct portable daemon");
    let dirs = resolve_app_dirs(Some(root.path()), None).expect("dirs");
    let deadline = Instant::now() + FIRST_START;
    let mut portable_ok = false;
    while Instant::now() < deadline {
        if let Ok(client) = dm_ipc::IpcClient::from_app_dirs(&dirs)
            && let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
            && let Ok(h) = rt.block_on(client.health())
        {
            portable_ok = h.portable;
            let _ = rt
                .block_on(client.shutdown(dm_protocol::v1::ShutdownRequest { timeout_ms: 2_000 }));
            break;
        }
        std::thread::sleep(Duration::from_millis(75));
    }
    let _ = child.wait();
    assert!(
        portable_ok,
        "downdeck-daemon launched directly next to .portable must enter portable mode"
    );
}

#[test]
fn oversize_frame_with_open_stdin_exits_4_without_hanging() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_downdeck-native-host"))
        .arg(dev_origin())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn host");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    // Deliberately keep `stdin` OPEN after writing an oversize prefix!
    stdin.write_all(&u32::MAX.to_le_bytes()).unwrap();
    stdin.flush().unwrap();

    let err_frame = read_frame(&mut stdout);
    assert_eq!(err_frame["error"]["code"], "frame_too_large");

    let start = Instant::now();
    let status = child.wait().expect("host must not hang on open stdin");
    assert_eq!(status.code(), Some(4));
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "shutdown hung for {:?}",
        start.elapsed()
    );
    drop(stdin);
}
