//! Phase 6 M6.2 (`2.1`/`2.2`): `ezdl --remote https://… --token-env … --pin-sha256 …` end to end.
//!
//! * The static CLI-surface and refuse-before-dialing tests need no daemon.
//! * The live tests drive the real `ezdl-daemon --listen-remote` (M6.1 `RemoteListener`). They look for
//!   a remote-capable daemon next to the `ezdl` binary (or in `EZDL_DAEMON_BIN`) - build it first with
//!   `cargo build -p dm-daemon --features remote`. If none is found the live tests are skipped
//!   with a loud message, unless `EZDL_REQUIRE_REMOTE_E2E=1` (set by the `remote-ci` job) turns that
//!   into a failure.

#![cfg(feature = "remote")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::io::{BufRead as _, BufReader};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const EZDL: &str = env!("CARGO_BIN_EXE_ezdl");
const SENTINEL_KEY: &str = "ezdl_SENTINEL1_c2VudGluZWxzZW50aW5lbHNlbnRpbmVsc2VudGluZWw";

fn ezdl(args: &[&str]) -> Command {
    let mut c = Command::new(EZDL);
    c.args(args)
        .env_remove("EZDL_REMOTE_TOKEN")
        .stdin(Stdio::null());
    c
}

fn run(mut c: Command) -> (Output, String) {
    let out = c.output().expect("run ezdl");
    let all = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out, all)
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

/// A loopback listener that records whether anything ever connected.
struct Probe {
    listener: TcpListener,
    port: u16,
}

impl Probe {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("probe");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().unwrap().port();
        Self { listener, port }
    }
    fn untouched(&self) -> bool {
        matches!(self.listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }
}

// ---------------------------------------------------------------------------------------------
// Static surface: no skip-verify, no `--token` argv, token never echoed
// ---------------------------------------------------------------------------------------------

/// Names of the sub-commands listed in a clap `--help` `Commands:` section.
fn subcommands(help: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_cmds = false;
    for line in help.lines() {
        if line.starts_with("Commands:") {
            in_cmds = true;
            continue;
        }
        if in_cmds {
            if line.trim().is_empty() || !line.starts_with(' ') {
                break;
            }
            if let Some(name) = line.split_whitespace().next()
                && name != "help"
            {
                out.push(name.to_owned());
            }
        }
    }
    out
}

fn help_of(path: &[String]) -> String {
    let mut args: Vec<&str> = path.iter().map(String::as_str).collect();
    args.push("--help");
    let (out, all) = run(ezdl(&args));
    assert!(out.status.success(), "{path:?} --help failed: {all}");
    all
}

#[test]
fn help_exposes_no_skip_verify_flag_and_no_token_argv() {
    let mut pages = vec![(Vec::<String>::new(), help_of(&[]))];
    let mut queue = vec![Vec::<String>::new()];
    while let Some(path) = queue.pop() {
        let help = help_of(&path);
        for sub in subcommands(&help) {
            let mut p = path.clone();
            p.push(sub);
            pages.push((p.clone(), help_of(&p)));
            queue.push(p);
        }
    }
    assert!(pages.len() > 10, "walked {} help pages", pages.len());

    let forbidden = [
        "--insecure",
        "--no-verify",
        "--skip-tls-verify",
        "--skip-verify",
        "--danger-accept-invalid-certs",
        "--accept-invalid",
        "--no-check-certificate",
        "--allow-invalid",
    ];
    for (path, help) in &pages {
        let lower = help.to_ascii_lowercase();
        for f in forbidden {
            assert!(!lower.contains(f), "`ezdl {path:?} --help` mentions {f}");
        }
        // `--token-env` is the only token flag; a bare `--token` (argv would leak to `ps`) must not exist.
        for (i, _) in lower.match_indices("--token") {
            assert!(
                lower[i..].starts_with("--token-env"),
                "`ezdl {path:?} --help` exposes a `--token…` flag other than --token-env"
            );
        }
    }
    let top = &pages[0].1;
    for needle in [
        "--remote",
        "--token-env",
        "--pin-sha256",
        "EZDL_REMOTE_TOKEN",
    ] {
        assert!(
            top.contains(needle),
            "top-level help must document {needle}"
        );
    }
    // clap itself rejects an attempt to pass the key on the command line.
    let (out, all) = run(ezdl(&[
        "--remote",
        "https://127.0.0.1:1",
        "--token",
        SENTINEL_KEY,
        "status",
    ]));
    assert_ne!(code(&out), 0);
    assert!(all.contains("unexpected argument"), "{all}");
    for flag in [
        "--insecure",
        "--no-verify",
        "--skip-tls-verify",
        "--danger-accept-invalid-certs",
    ] {
        let (out, _) = run(ezdl(&["--remote", "https://127.0.0.1:1", flag, "status"]));
        assert_ne!(code(&out), 0, "{flag} must not exist");
    }
}

// ---------------------------------------------------------------------------------------------
// Refusals before dialing
// ---------------------------------------------------------------------------------------------

#[test]
fn plaintext_and_malformed_remote_urls_are_refused_before_dialing() {
    let probe = Probe::new();
    let port = probe.port;
    for url in [
        format!("http://127.0.0.1:{port}"),
        format!("HTTP://127.0.0.1:{port}"),
        format!("https://user:pass@127.0.0.1:{port}"),
        format!("https://127.0.0.1:{port}/v1"),
        format!("https://127.0.0.1:{port}?x=1"),
        "ftp://example.com".to_owned(),
        "example.com".to_owned(),
    ] {
        let mut c = ezdl(&["--remote", &url, "status"]);
        c.env("EZDL_REMOTE_TOKEN", SENTINEL_KEY);
        let (out, all) = run(c);
        assert_eq!(code(&out), 2, "{url}: {all}");
        assert!(all.contains("invalid remote URL"), "{url}: {all}");
        assert!(!all.contains(SENTINEL_KEY), "{url}: token echoed: {all}");
    }
    // The headline case: plaintext is refused even with no token configured at all.
    let (out, all) = run(ezdl(&[
        "--remote",
        &format!("http://127.0.0.1:{port}"),
        "status",
    ]));
    assert_eq!(code(&out), 2, "{all}");
    assert!(all.contains("plaintext http:// is refused"), "{all}");
    assert!(probe.untouched(), "ezdl must not have dialed");
}

#[test]
fn token_env_errors_are_actionable_and_never_echo_a_key() {
    let probe = Probe::new();
    let url = format!("https://127.0.0.1:{}", probe.port);
    let portable = tempfile::tempdir().expect("tmp");
    let p = portable.path().to_string_lossy().into_owned();

    // Missing: names the variable and the flag.
    let (out, all) = run(ezdl(&["--portable", &p, "--remote", &url, "status"]));
    assert_eq!(code(&out), 2, "{all}");
    assert!(
        all.contains("EZDL_REMOTE_TOKEN") && all.contains("--token-env"),
        "{all}"
    );
    // Custom name + empty value.
    let mut c = ezdl(&[
        "--portable",
        &p,
        "--remote",
        &url,
        "--token-env",
        "MY_EZDL_KEY",
        "status",
    ]);
    c.env("MY_EZDL_KEY", "   ");
    let (out, all) = run(c);
    assert_eq!(code(&out), 2, "{all}");
    assert!(
        all.contains("MY_EZDL_KEY") && all.contains("not set or empty"),
        "{all}"
    );
    // The key pasted as the variable NAME is refused without being echoed.
    let (out, all) = run(ezdl(&[
        "--remote",
        &url,
        "--token-env",
        SENTINEL_KEY,
        "status",
    ]));
    assert_eq!(code(&out), 2, "{all}");
    assert!(all.contains("NAME of an environment variable"), "{all}");
    assert!(!all.contains(SENTINEL_KEY), "key must not be echoed: {all}");
    // An invalid key shape is refused locally, again without echoing it.
    let mut c = ezdl(&["--remote", &url, "status"]);
    c.env("EZDL_REMOTE_TOKEN", "bad key with spaces");
    let (out, all) = run(c);
    assert_eq!(code(&out), 2, "{all}");
    assert!(!all.contains("bad key with spaces"), "{all}");

    // `--remote` never auto-starts a local daemon (no run dir / token appears).
    assert!(
        !portable.path().join("data").join("run").exists(),
        "a local daemon must not be started or prepared"
    );
    assert!(probe.untouched());
}

#[test]
fn pin_flag_requires_remote_and_must_be_well_formed() {
    let (out, all) = run(ezdl(&["--pin-sha256", &"ab".repeat(32), "status"]));
    assert_ne!(code(&out), 0, "{all}");
    assert!(all.contains("--remote"), "{all}");
    let probe = Probe::new();
    let url = format!("https://127.0.0.1:{}", probe.port);
    for bad in [
        "zz",
        &"ab".repeat(31),
        &"gg".repeat(32),
        &format!("{} ", "ab".repeat(32)),
    ] {
        let mut c = ezdl(&["--remote", &url, "--pin-sha256", bad, "status"]);
        c.env("EZDL_REMOTE_TOKEN", SENTINEL_KEY);
        let (out, all) = run(c);
        assert_eq!(code(&out), 2, "{bad}: {all}");
        assert!(all.contains("invalid --pin-sha256"), "{bad}: {all}");
    }
    assert!(probe.untouched());
}

#[test]
fn local_only_subcommands_fail_fast_and_never_dial() {
    let probe = Probe::new();
    let url = format!("https://127.0.0.1:{}", probe.port);
    for args in [
        vec!["daemon", "start"],
        vec!["daemon", "stop"],
        vec!["daemon", "status"],
        vec!["native-host", "status"],
        vec!["remote", "key", "list"],
        vec!["remote", "key", "create", "--label", "x"],
        vec![
            "remote",
            "cert",
            "generate",
            "--out-cert",
            "c.pem",
            "--out-key",
            "k.pem",
        ],
        vec!["vault", "delete", "webhook"],
    ] {
        let mut full = vec!["--remote", url.as_str()];
        full.extend(args.iter().copied());
        let mut c = ezdl(&full);
        c.env("EZDL_REMOTE_TOKEN", SENTINEL_KEY);
        let (out, all) = run(c);
        assert_eq!(code(&out), 2, "{args:?}: {all}");
        assert!(
            all.contains("cannot be combined with --remote"),
            "{args:?}: {all}"
        );
        assert!(!all.contains(SENTINEL_KEY), "{args:?}: {all}");
    }
    assert!(probe.untouched());
}

// ---------------------------------------------------------------------------------------------
// Live: the real remote-capable daemon
// ---------------------------------------------------------------------------------------------

fn daemon_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("EZDL_DAEMON_BIN") {
        return PathBuf::from(p);
    }
    let exe = Path::new(EZDL);
    exe.with_file_name(format!("ezdl-daemon{}", std::env::consts::EXE_SUFFIX))
}

/// `Some(path)` when a daemon with `--listen-remote` is available.
fn remote_daemon() -> Option<PathBuf> {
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
        std::env::var("EZDL_REQUIRE_REMOTE_E2E").as_deref() != Ok("1"),
        "EZDL_REQUIRE_REMOTE_E2E=1 but no remote-capable ezdl-daemon at {} \
         (build: cargo build -p dm-daemon --features remote)",
        bin.display()
    );
    eprintln!(
        "SKIPPED live remote tests: no remote-capable ezdl-daemon at {}",
        bin.display()
    );
    None
}

struct Live {
    _dir: tempfile::TempDir,
    child: Child,
    port: u16,
    url: String,
    pin: String,
    key: String,
    portable: PathBuf,
    log: PathBuf,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_live(daemon: &Path, scope: &str) -> Live {
    let dir = tempfile::tempdir().expect("tmp");
    let cert = dir.path().join("cert.pem");
    let key_file = dir.path().join("key.pem");

    // The fingerprint comes straight out of `ezdl remote cert generate` (colon-separated upper case).
    let (out, all) = run(ezdl(&[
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
    fn cmd(&self, args: &[&str], pinned: bool) -> Command {
        let mut full: Vec<&str> = vec!["--remote", &self.url];
        if pinned {
            full.extend(["--pin-sha256", &self.pin]);
        }
        full.extend(args);
        let mut c = ezdl(&full);
        c.env("EZDL_REMOTE_TOKEN", &self.key);
        c
    }
}

fn assert_no_key(live: &Live, all: &str, what: &str) {
    assert!(
        !all.contains(&live.key),
        "{what}: the API key leaked: {all}"
    );
    assert!(
        !all.contains(SENTINEL_KEY),
        "{what}: sentinel leaked: {all}"
    );
}

#[test]
fn pinned_self_signed_remote_serves_status_list_add_and_refuses_ssrf() {
    let Some(daemon) = remote_daemon() else {
        return;
    };
    let live = start_live(&daemon, "control");

    // status
    let (out, all) = run(live.cmd(&["--json", "status"], true));
    assert!(out.status.success(), "{all}");
    let health: serde_json::Value = serde_json::from_slice(&out.stdout).expect("health json");
    assert_eq!(health["api_version"], 1, "{all}");
    assert_no_key(&live, &all, "status");

    // list
    let (out, all) = run(live.cmd(&["--json", "list"], true));
    assert!(out.status.success(), "{all}");
    assert_no_key(&live, &all, "list");

    // add (paused: no network traffic is needed to prove the control path)
    let (out, all) = run(live.cmd(
        &["--json", "add", "https://example.com/e2e.bin", "--paused"],
        true,
    ));
    assert!(out.status.success(), "{all}");
    let added: serde_json::Value = serde_json::from_slice(&out.stdout).expect("add json");
    assert!(added["id"].as_str().is_some(), "{all}");
    assert_no_key(&live, &all, "add");

    // SSRF proof: --allow-private-network is forced off for every remote caller.
    for target in [
        "http://127.0.0.1:9/x.bin",
        "http://169.254.169.254/latest/meta-data",
    ] {
        let (out, all) = run(live.cmd(&["add", target, "--allow-private-network"], true));
        assert_ne!(code(&out), 0, "{target}: {all}");
        assert!(
            all.to_ascii_lowercase().contains("ssrf"),
            "{target}: expected an SSRF refusal: {all}"
        );
        assert_no_key(&live, &all, "ssrf");
    }

    // Local-only key management is unreachable remotely even with a valid key.
    let (out, all) = run(live.cmd(&["status", "00000000-0000-0000-0000-000000000000"], true));
    assert_ne!(code(&out), 0, "{all}");
    assert_no_key(&live, &all, "status <missing id>");
}

#[test]
fn wrong_pin_wrong_key_and_missing_trust_all_fail_closed_without_echoing_the_key() {
    let Some(daemon) = remote_daemon() else {
        return;
    };
    let live = start_live(&daemon, "read");

    // Wrong pin: the handshake fails.
    let mut wrong = live.pin.clone();
    wrong.replace_range(0..2, if wrong.starts_with("00") { "11" } else { "00" });
    let mut c = ezdl(&["--remote", &live.url, "--pin-sha256", &wrong, "status"]);
    c.env("EZDL_REMOTE_TOKEN", &live.key);
    let (out, all) = run(c);
    assert_eq!(code(&out), 1, "{all}");
    assert!(
        all.contains("does not match the pinned fingerprint"),
        "{all}"
    );
    assert_no_key(&live, &all, "wrong pin");

    // No pin: the platform verifier rejects the self-signed certificate.
    let (out, all) = run(live.cmd(&["status"], false));
    assert_eq!(code(&out), 1, "{all}");
    assert!(
        all.contains("TLS handshake") && all.contains("UnknownIssuer"),
        "{all}"
    );
    assert_no_key(&live, &all, "platform verifier");

    // Wrong key over a correct pin: a typed 401, key not echoed.
    let mut c = ezdl(&["--remote", &live.url, "--pin-sha256", &live.pin, "status"]);
    c.env("EZDL_REMOTE_TOKEN", SENTINEL_KEY);
    let (out, all) = run(c);
    assert_eq!(code(&out), 1, "{all}");
    assert!(
        all.to_ascii_lowercase().contains("authentication failed"),
        "{all}"
    );
    assert_no_key(&live, &all, "wrong key");

    // A `read` key cannot control: 403 from the scope table, still no leak.
    let (out, all) = run(live.cmd(&["pause", "--all"], true));
    assert_ne!(code(&out), 0, "{all}");
    assert_no_key(&live, &all, "read key pause");
    // ... and the daemon log never contains the key either.
    let log = std::fs::read_to_string(&live.log).unwrap_or_default();
    assert!(!log.contains(&live.key), "daemon log leaked the key");
    assert!(live.portable.exists());
    assert!(live.port != 0);
}

#[test]
fn status_watch_streams_live_events_over_wss_with_a_pinned_certificate() {
    let Some(daemon) = remote_daemon() else {
        return;
    };
    let live = start_live(&daemon, "control");

    let mut watch = live
        .cmd(&["--json", "status", "--watch"], true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");
    let stdout = watch.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    // Let the WSS handshake complete, then generate real state changes.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        watch.try_wait().unwrap().is_none(),
        "`status --watch` exited early (WSS handshake failed?)"
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut seen = Vec::new();
    let mut found = false;
    let mut counter = 0;
    while Instant::now() < deadline && !found {
        counter += 1;
        let url = format!("https://example.com/wss-{counter}.bin");
        let (out, all) = run(live.cmd(&["--json", "add", &url, "--paused"], true));
        assert!(out.status.success(), "{all}");
        let id = serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (out, all) = run(live.cmd(&["cancel", &id], true));
        assert!(out.status.success(), "{all}");
        while let Ok(line) = rx.recv_timeout(Duration::from_millis(1200)) {
            seen.push(line.clone());
            if line.contains(&id) {
                found = true;
                break;
            }
        }
    }
    let _ = watch.kill();
    let _ = watch.wait();
    assert!(
        found,
        "no event for the enqueued download arrived over WSS; saw {seen:?}"
    );
    assert!(
        seen.iter().all(|l| !l.contains(&live.key)),
        "key leaked into the event stream output"
    );
    let _: Option<SocketAddr> = None;
}
