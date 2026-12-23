//! `ezdl` against a real local daemon in a portable folder. The daemon binary is looked for next to
//! `ezdl`; `cargo test --workspace` builds both.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod common;
use common::{code, daemon_bin, ezdl, run};

const SENTINEL: &str = "hunter2-SENTINEL";

struct Local {
    dir: tempfile::TempDir,
    daemon: Child,
}

impl Drop for Local {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl Local {
    fn start() -> Option<Self> {
        let binary = daemon_bin();
        if !binary.exists() {
            eprintln!("SKIPPED: no ezdl-daemon at {}", binary.display());
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let daemon = Command::new(binary)
            .arg("--portable")
            .arg(dir.path().join("portable"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn daemon");
        let local = Self { dir, daemon };
        let deadline = Instant::now() + Duration::from_secs(40);
        while !run(local.ezdl(&["status"])).0.status.success() {
            assert!(Instant::now() < deadline, "the daemon never became ready");
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(local)
    }

    fn portable(&self) -> PathBuf {
        self.dir.path().join("portable")
    }

    fn ezdl(&self, args: &[&str]) -> Command {
        let portable = self.portable();
        let mut all = vec!["--portable", portable.to_str().unwrap(), "--no-autostart"];
        all.extend(args);
        ezdl(&all)
    }

    /// Runs `ezdl` with `input` on its standard input.
    fn with_input(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .ezdl(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // `ezdl` may refuse the command before it has read everything.
        let _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        child.wait_with_output().unwrap()
    }
}

/// A server that answers every request with `body` and reports the request heads.
fn serve(body: &'static str) -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (heads, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = String::new();
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let Ok(line) = line else { break };
                if line.is_empty() {
                    break;
                }
                head += &line;
                head.push('\n');
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = heads.send(head);
        }
    });
    (port, seen)
}

#[test]
fn a_curl_command_as_an_argument_exits_with_2_and_is_not_repeated() {
    let command = format!("curl https://example.com/f -H 'Cookie: s={SENTINEL}'");
    let equals = format!("--curl={command}");
    for args in [
        vec!["add", "--curl", &command],
        vec!["add", &equals],
        vec!["add", "--curl", "./file.txt"],
    ] {
        let (out, all) = run(ezdl(&args));
        assert_eq!(code(&out), 2, "{all}");
        assert!(all.contains("standard input"), "{all}");
        assert!(all.contains("ezdl add --curl -"), "{all}");
        assert!(!all.contains(SENTINEL), "{all}");
    }
    // The command replaces the address.
    let (out, _) = run(ezdl(&["add", "https://example.com/f", "--curl", "-"]));
    assert_eq!(code(&out), 2);
}

#[test]
fn a_curl_command_from_standard_input_is_downloaded() {
    let Some(local) = Local::start() else { return };
    let (port, heads) = serve("content");
    let folder = local.dir.path().join("files");
    std::fs::create_dir(&folder).unwrap();
    let command = format!(
        "curl 'http://127.0.0.1:{port}/f?id=1' \\\n  -H 'X-Custom: {SENTINEL}' \\\n  \
         -b 'session=1' \\\n  -k \\\n  -o report.txt"
    );
    let add = [
        "add",
        "--curl",
        "-",
        "--allow-private-network",
        "--wait",
        "--dir",
        folder.to_str().unwrap(),
    ];
    let out = local.with_input(&add, &command);
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{errors}");
    assert!(
        errors.contains("warning: `--insecure` is ignored"),
        "{errors}"
    );
    assert!(!errors.contains(SENTINEL), "{errors}");
    assert_eq!(
        std::fs::read(folder.join("report.txt")).unwrap(),
        b"content"
    );
    let head = heads
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .to_lowercase();
    assert!(
        head.contains(&format!("x-custom: {}", SENTINEL.to_lowercase())),
        "{head}"
    );
    assert!(head.contains("cookie: session=1"), "{head}");

    // Refused text reaches no daemon and shows no secret.
    for refused in [
        format!("curl https://example.com/ -u admin:{SENTINEL}"),
        format!("curl https://example.com/ -H 'Cookie: {SENTINEL}' -o ../x"),
        format!("wget {SENTINEL}"),
        String::new(),
    ] {
        let out = local.with_input(&["add", "--curl", "-"], &refused);
        let all = format!("{out:?}");
        assert!(!out.status.success(), "{all}");
        assert!(!all.contains(SENTINEL), "{all}");
    }

    // `ezdl why` for a download that is over: nothing to say, and no advice.
    let (_, listed) = run(local.ezdl(&["list", "--json"]));
    let listed: serde_json::Value = serde_json::from_str(listed.trim()).expect("list");
    let id = listed["items"][0]["id"].as_str().expect("id").to_owned();
    let (out, text) = run(local.ezdl(&["why", &id]));
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("not transferring") && !text.contains("You can"),
        "{text}"
    );
    let (_, json) = run(local.ezdl(&["--json", "why", &id]));
    let json: serde_json::Value = serde_json::from_str(json.trim()).expect("json");
    assert_eq!(json["cause"], "unknown");
    assert!(!run(local.ezdl(&["why", "no-such-id"])).0.status.success());
}

/// Neither command needs the internet to give its answer here.
#[test]
fn sidecar_commands_reach_the_local_daemon() {
    let Some(local) = Local::start() else { return };
    let (out, all) = run(local.ezdl(&["sidecar", "rollback", "deno"]));
    assert_eq!(code(&out), 1, "{all}");
    assert!(all.contains("error:"), "{all}");
    for action in ["check-update", "update"] {
        let (out, all) = run(local.ezdl(&["sidecar", action, "no-such-tool"]));
        assert_eq!(code(&out), 1, "{all}");
        assert!(all.contains("error:"), "{all}");
    }
    let (_, help) = run(ezdl(&["sidecar", "update", "--help"]));
    assert!(help.contains("--yes"), "{help}");
}
