//! Phase 6 M6.2 (`2.1`/`2.2`): `downdeck --remote https://… --token-env … --pin-sha256 …` end to end.
//!
//! * The static CLI-surface and refuse-before-dialing tests need no daemon.
//! * The live tests drive the real `downdeck-daemon --listen-remote` (M6.1 `RemoteListener`). They look for
//!   a remote-capable daemon next to the `downdeck` binary (or in `DOWNDECK_DAEMON_BIN`) - build it first with
//!   `cargo build -p dm-daemon --features remote`. If none is found the live tests are skipped
//!   with a loud message, unless `DOWNDECK_REQUIRE_REMOTE_E2E=1` (set by the `remote-ci` job) turns that
//!   into a failure.

#![cfg(feature = "remote")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::io::{BufRead as _, BufReader};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod common;
use common::{Probe, SENTINEL_KEY, assert_no_key, code, downdeck, remote_daemon, run, start_live};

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
    let (out, all) = run(downdeck(&args));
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
            assert!(
                !lower.contains(f),
                "`downdeck {path:?} --help` mentions {f}"
            );
        }
        // `--token-env` is the only token flag; a bare `--token` (argv would leak to `ps`) must not exist.
        for (i, _) in lower.match_indices("--token") {
            assert!(
                lower[i..].starts_with("--token-env"),
                "`downdeck {path:?} --help` exposes a `--token…` flag other than --token-env"
            );
        }
    }
    let top = &pages[0].1;
    for needle in [
        "--remote",
        "--token-env",
        "--pin-sha256",
        "DOWNDECK_REMOTE_TOKEN",
    ] {
        assert!(
            top.contains(needle),
            "top-level help must document {needle}"
        );
    }
    // clap itself rejects an attempt to pass the key on the command line.
    let (out, all) = run(downdeck(&[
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
        let (out, _) = run(downdeck(&[
            "--remote",
            "https://127.0.0.1:1",
            flag,
            "status",
        ]));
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
        let mut c = downdeck(&["--remote", &url, "status"]);
        c.env("DOWNDECK_REMOTE_TOKEN", SENTINEL_KEY);
        let (out, all) = run(c);
        assert_eq!(code(&out), 2, "{url}: {all}");
        assert!(all.contains("invalid remote URL"), "{url}: {all}");
        assert!(!all.contains(SENTINEL_KEY), "{url}: token echoed: {all}");
    }
    // The headline case: plaintext is refused even with no token configured at all.
    let (out, all) = run(downdeck(&[
        "--remote",
        &format!("http://127.0.0.1:{port}"),
        "status",
    ]));
    assert_eq!(code(&out), 2, "{all}");
    assert!(all.contains("plaintext http:// is refused"), "{all}");
    assert!(probe.untouched(), "downdeck must not have dialed");
}

#[test]
fn token_env_errors_are_actionable_and_never_echo_a_key() {
    let probe = Probe::new();
    let url = format!("https://127.0.0.1:{}", probe.port);
    let portable = tempfile::tempdir().expect("tmp");
    let p = portable.path().to_string_lossy().into_owned();

    // Missing: names the variable and the flag.
    let (out, all) = run(downdeck(&["--portable", &p, "--remote", &url, "status"]));
    assert_eq!(code(&out), 2, "{all}");
    assert!(
        all.contains("DOWNDECK_REMOTE_TOKEN") && all.contains("--token-env"),
        "{all}"
    );
    // Custom name + empty value.
    let mut c = downdeck(&[
        "--portable",
        &p,
        "--remote",
        &url,
        "--token-env",
        "MY_DOWNDECK_KEY",
        "status",
    ]);
    c.env("MY_DOWNDECK_KEY", "   ");
    let (out, all) = run(c);
    assert_eq!(code(&out), 2, "{all}");
    assert!(
        all.contains("MY_DOWNDECK_KEY") && all.contains("not set or empty"),
        "{all}"
    );
    // The key pasted as the variable NAME is refused without being echoed.
    let (out, all) = run(downdeck(&[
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
    let mut c = downdeck(&["--remote", &url, "status"]);
    c.env("DOWNDECK_REMOTE_TOKEN", "bad key with spaces");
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
    let (out, all) = run(downdeck(&["--pin-sha256", &"ab".repeat(32), "status"]));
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
        let mut c = downdeck(&["--remote", &url, "--pin-sha256", bad, "status"]);
        c.env("DOWNDECK_REMOTE_TOKEN", SENTINEL_KEY);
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
        vec!["sidecar", "check-update", "deno"],
        vec!["sidecar", "update", "deno", "--yes"],
        vec!["sidecar", "rollback", "deno"],
        vec!["sftp", "approve-host-key", "host", "ssh-ed25519 AAAA"],
        vec!["signing-key", "list"],
        vec!["signing-key", "add", "x", "RWAAAA"],
        vec!["signing-key", "remove", "0000000000000000"],
        vec!["receipt", "verify", "x.downdeck-receipt.json"],
    ] {
        let mut full = vec!["--remote", url.as_str()];
        full.extend(args.iter().copied());
        let mut c = downdeck(&full);
        c.env("DOWNDECK_REMOTE_TOKEN", SENTINEL_KEY);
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
    let mut c = downdeck(&["--remote", &live.url, "--pin-sha256", &wrong, "status"]);
    c.env("DOWNDECK_REMOTE_TOKEN", &live.key);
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
    let mut c = downdeck(&["--remote", &live.url, "--pin-sha256", &live.pin, "status"]);
    c.env("DOWNDECK_REMOTE_TOKEN", SENTINEL_KEY);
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
}
