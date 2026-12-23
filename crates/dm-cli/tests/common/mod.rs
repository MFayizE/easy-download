//! Shared harness: the real `downdeck` binary and a real remote-capable `downdeck-daemon`.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines
)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub const DOWNDECK: &str = env!("CARGO_BIN_EXE_downdeck");
pub const SENTINEL_KEY: &str = "ddk_SENTINEL1_c2VudGluZWxzZW50aW5lbHNlbnRpbmVsc2VudGluZWw";

pub fn downdeck(args: &[&str]) -> Command {
    let mut c = Command::new(DOWNDECK);
    c.args(args)
        .env_remove("DOWNDECK_REMOTE_TOKEN")
        .stdin(Stdio::null());
    c
}

pub fn run(mut c: Command) -> (Output, String) {
    let out = c.output().expect("run downdeck");
    let all = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out, all)
}

pub fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

/// A loopback listener that records whether anything ever connected.
pub struct Probe {
    pub listener: TcpListener,
    pub port: u16,
}

impl Probe {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("probe");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().unwrap().port();
        Self { listener, port }
    }
    pub fn untouched(&self) -> bool {
        matches!(self.listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }
}

// ---------------------------------------------------------------------------------------------
// Live: the real remote-capable daemon
// ---------------------------------------------------------------------------------------------

pub fn daemon_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("DOWNDECK_DAEMON_BIN") {
        return PathBuf::from(p);
    }
    let exe = Path::new(DOWNDECK);
    exe.with_file_name(format!("downdeck-daemon{}", std::env::consts::EXE_SUFFIX))
}

/// `Some(path)` when a daemon with `--listen-remote` is available.
pub fn remote_daemon() -> Option<PathBuf> {
    let bin = daemon_bin();
    let capable = bin.exists()
        && Command::new(&bin)
            .arg("--help")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("--listen-remote"));
    if capable {
        return Some(bin);
    }
    assert!(
        std::env::var("DOWNDECK_REQUIRE_REMOTE_E2E").as_deref() != Ok("1"),
        "DOWNDECK_REQUIRE_REMOTE_E2E=1 but no remote-capable downdeck-daemon at {} \
         (build: cargo build -p dm-daemon --features remote)",
        bin.display()
    );
    eprintln!(
        "SKIPPED live remote tests: no remote-capable downdeck-daemon at {}",
        bin.display()
    );
    None
}

pub struct Live {
    pub _dir: tempfile::TempDir,
    pub child: Child,
    pub port: u16,
    pub url: String,
    pub pin: String,
    pub key: String,
    pub portable: PathBuf,
    pub log: PathBuf,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub fn start_live(daemon: &Path, scope: &str) -> Live {
    let dir = tempfile::tempdir().expect("tmp");
    let cert = dir.path().join("cert.pem");
    let key_file = dir.path().join("key.pem");

    // The fingerprint comes straight out of `downdeck remote cert generate` (colon-separated upper case).
    let (out, all) = run(downdeck(&[
        "remote",
        "cert",
        "generate",
        "--json",
        "--out-cert",
        &cert.to_string_lossy(),
        "--out-key",
        &key_file.to_string_lossy(),
    ]));
    assert!(out.status.success(), "cert generate: {all}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let pin = json["sha256"].as_str().expect("sha256").to_owned();

    let portable = dir.path().join("portable");
    let created = Command::new(daemon)
        .arg("--portable")
        .arg(&portable)
        .args(["remote-key", "create", "--label", "e2e", "--scope", scope])
        .output()
        .expect("remote-key create");
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let key = String::from_utf8(created.stdout).unwrap().trim().to_owned();

    let port = free_port();
    let root = dir.path().join("dest-root");
    let log = dir.path().join("daemon.log");
    let log_file = std::fs::File::create(&log).unwrap();
    let child = Command::new(daemon)
        .arg("--portable")
        .arg(&portable)
        .args(["--listen-remote", &format!("127.0.0.1:{port}")])
        .arg("--tls-cert")
        .arg(&cert)
        .arg("--tls-key")
        .arg(&key_file)
        .args(["--public-origin", &format!("https://localhost:{port}")])
        .arg("--remote-dest-root")
        .arg(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file.try_clone().unwrap()))
        .stderr(Stdio::from(log_file))
        .spawn()
        .expect("spawn daemon");
    let live = Live {
        url: format!("https://127.0.0.1:{port}"),
        _dir: dir,
        child,
        port,
        pin,
        key,
        portable,
        log,
    };

    // Wait until a pinned `status` succeeds.
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let (out, _) = run(live.cmd(&["status"], true));
        if out.status.success() {
            return live;
        }
        assert!(
            Instant::now() < deadline,
            "remote daemon never became ready:\n{}",
            std::fs::read_to_string(&live.log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(150));
    }
}

impl Live {
    pub fn cmd(&self, args: &[&str], pinned: bool) -> Command {
        let mut full: Vec<&str> = vec!["--remote", &self.url];
        if pinned {
            full.extend(["--pin-sha256", &self.pin]);
        }
        full.extend(args);
        let mut c = downdeck(&full);
        c.env("DOWNDECK_REMOTE_TOKEN", &self.key);
        c
    }
}

pub fn assert_no_key(live: &Live, all: &str, what: &str) {
    assert!(
        !all.contains(&live.key),
        "{what}: the API key leaked: {all}"
    );
    assert!(
        !all.contains(SENTINEL_KEY),
        "{what}: sentinel leaked: {all}"
    );
}
