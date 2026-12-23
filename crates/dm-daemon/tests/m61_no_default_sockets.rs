//! Phase 6 M6.1 proof: a daemon started WITHOUT `--listen-remote` opens **zero** TCP (or UDP-less
//! stream) listening sockets. The only transport is the OS-secured local IPC (UDS / named pipe).
//! Runs for the default build and for `--features remote` builds alike.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use tempfile::TempDir;

struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Listening TCP sockets owned by `pid` (`ip:port` strings); `Err` when the platform tool is missing.
fn listening_tcp_sockets(pid: u32) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        let out = Command::new("netstat")
            .args(["-ano", "-p", "tcp"])
            .output()
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text
            .lines()
            .filter(|l| l.contains("LISTENING"))
            .filter_map(|l| {
                let cols: Vec<&str> = l.split_whitespace().collect();
                (cols.last().and_then(|p| p.parse::<u32>().ok()) == Some(pid))
                    .then(|| cols[1].to_owned())
            })
            .collect())
    }
    #[cfg(target_os = "linux")]
    {
        use std::collections::HashSet;
        let mut inodes = HashSet::new();
        for entry in std::fs::read_dir(format!("/proc/{pid}/fd"))
            .map_err(|e| e.to_string())?
            .flatten()
        {
            if let Ok(target) = std::fs::read_link(entry.path()) {
                let t = target.to_string_lossy().into_owned();
                if let Some(inode) = t.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')) {
                    inodes.insert(inode.to_owned());
                }
            }
        }
        let mut found = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let text = std::fs::read_to_string(table).unwrap_or_default();
            for line in text.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                // st == 0A is TCP_LISTEN; column 9 is the socket inode.
                if cols.len() > 9 && cols[3] == "0A" && inodes.contains(cols[9]) {
                    found.push(cols[1].to_owned());
                }
            }
        }
        Ok(found)
    }
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("lsof")
            .args([
                "-nP",
                "-iTCP",
                "-sTCP:LISTEN",
                "-a",
                "-p",
                &pid.to_string(),
                "-Fn",
            ])
            .output()
            .map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.starts_with('n'))
            .map(ToOwned::to_owned)
            .collect())
    }
}

#[tokio::test]
async fn daemon_without_listen_remote_opens_no_tcp_listening_socket() {
    let dir = TempDir::new().expect("tempdir");
    let portable: PathBuf = dir.path().join("portable");
    let child = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon")))
        .arg("--portable")
        .arg(&portable)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");
    let pid = child.id();
    let _guard = Guard(child);

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs");
    let deadline = Instant::now() + Duration::from_secs(20);
    let client = loop {
        if let Ok(c) = IpcClient::from_app_dirs(&dirs)
            && c.health().await.is_ok()
        {
            break c;
        }
        assert!(Instant::now() < deadline, "daemon never became healthy");
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    // Exercise the daemon a little so lazily-created sockets would exist by now.
    for _ in 0..5 {
        client.health().await.expect("health");
    }
    let sockets = listening_tcp_sockets(pid).expect("socket enumeration tool available");
    assert!(
        sockets.is_empty(),
        "the default daemon must not open any TCP listening socket, found {sockets:?}"
    );
}

/// Positive control: the enumerator really sees a listening socket (so the zero above is real).
#[test]
fn socket_enumerator_detects_a_known_listener() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().expect("addr").port();
    let found = listening_tcp_sockets(std::process::id()).expect("enumeration");
    assert!(
        found.iter().any(|s| s.contains(&format!(":{port}"))
            || s.to_ascii_uppercase().contains(&format!("{port:04X}"))),
        "enumerator missed port {port}: {found:?}"
    );
}
