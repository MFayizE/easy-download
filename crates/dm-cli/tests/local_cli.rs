//! `downdeck` against a real local daemon in a portable folder. The daemon binary is looked for next to
//! `downdeck`; `cargo test --workspace` builds both.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod common;
use common::{code, daemon_bin, downdeck, run};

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
            eprintln!("SKIPPED: no downdeck-daemon at {}", binary.display());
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
        while !run(local.downdeck(&["status"])).0.status.success() {
            assert!(Instant::now() < deadline, "the daemon never became ready");
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(local)
    }

    fn portable(&self) -> PathBuf {
        self.dir.path().join("portable")
    }

    fn downdeck(&self, args: &[&str]) -> Command {
        let portable = self.portable();
        let mut all = vec!["--portable", portable.to_str().unwrap(), "--no-autostart"];
        all.extend(args);
        downdeck(&all)
    }

    /// Runs `downdeck` with `input` on its standard input.
    fn with_input(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .downdeck(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // `downdeck` may refuse the command before it has read everything.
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
        let (out, all) = run(downdeck(&args));
        assert_eq!(code(&out), 2, "{all}");
        assert!(all.contains("standard input"), "{all}");
        assert!(all.contains("downdeck add --curl -"), "{all}");
        assert!(!all.contains(SENTINEL), "{all}");
    }
    // The command replaces the address.
    let (out, _) = run(downdeck(&["add", "https://example.com/f", "--curl", "-"]));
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

    // `downdeck why` for a download that is over: nothing to say, and no advice.
    let (_, listed) = run(local.downdeck(&["list", "--json"]));
    let listed: serde_json::Value = serde_json::from_str(listed.trim()).expect("list");
    let id = listed["items"][0]["id"].as_str().expect("id").to_owned();
    let (out, text) = run(local.downdeck(&["why", &id]));
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("not transferring") && !text.contains("You can"),
        "{text}"
    );
    let (_, json) = run(local.downdeck(&["--json", "why", &id]));
    let json: serde_json::Value = serde_json::from_str(json.trim()).expect("json");
    assert_eq!(json["cause"], "unknown");
    assert!(
        !run(local.downdeck(&["why", "no-such-id"]))
            .0
            .status
            .success()
    );
}

/// Neither command needs the internet to give its answer here.
#[test]
fn sidecar_commands_reach_the_local_daemon() {
    let Some(local) = Local::start() else { return };
    let (out, all) = run(local.downdeck(&["sidecar", "rollback", "deno"]));
    assert_eq!(code(&out), 1, "{all}");
    assert!(all.contains("error:"), "{all}");
    for action in ["check-update", "update"] {
        let (out, all) = run(local.downdeck(&["sidecar", action, "no-such-tool"]));
        assert_eq!(code(&out), 1, "{all}");
        assert!(all.contains("error:"), "{all}");
    }
    let (_, help) = run(downdeck(&["sidecar", "update", "--help"]));
    assert!(help.contains("--yes"), "{help}");
}

/// The author of minisign published this key and signature of the text `test`.
const UPSTREAM_KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
const UPSTREAM_SIGNATURE: &str = "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1556193335\tfile:test
y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==
";

/// Downloads `body`, from an address that carries a secret, and returns the ID and the file.
fn download(local: &Local, body: &'static str) -> (String, PathBuf) {
    let (port, _heads) = serve(body);
    let folder = local.dir.path().join("files");
    std::fs::create_dir_all(&folder).unwrap();
    let url = format!("http://127.0.0.1:{port}/setup.bin?token={SENTINEL}#part");
    let (out, all) = run(local.downdeck(&[
        "add",
        &url,
        "--allow-private-network",
        "--wait",
        "--dir",
        folder.to_str().unwrap(),
    ]));
    assert!(out.status.success(), "{all}");
    let (_, listed) = run(local.downdeck(&["list", "--json"]));
    let listed: serde_json::Value = serde_json::from_str(listed.trim()).expect("list");
    let id = listed["items"][0]["id"].as_str().expect("id").to_owned();
    (id, folder.join("setup.bin"))
}

#[test]
fn a_download_leaves_the_list_with_or_without_its_file() {
    let Some(local) = Local::start() else { return };
    let (id, file) = download(&local, "content");
    let (out, all) = run(local.downdeck(&["remove", &id]));
    assert!(out.status.success(), "{all}");
    assert!(file.exists());
    std::fs::remove_file(&file).unwrap();

    let (id, file) = download(&local, "content");
    let (out, all) = run(local.downdeck(&["resume", &id, "--restart"]));
    assert!(out.status.success(), "{all}");
    let (out, all) = run(local.downdeck(&["remove", &id, "--trash", "--delete-files"]));
    assert_eq!(code(&out), 2, "one or the other: {all}");
    let (out, all) = run(local.downdeck(&["remove", &id, "--delete-files"]));
    assert!(out.status.success(), "{all}");
    assert!(!file.exists());
    let (out, all) = run(local.downdeck(&["remove", &id]));
    assert_eq!(code(&out), 1, "it is gone: {all}");
}

/// Task 5.1: `signing-key list|add|remove` and `verify --signature`.
#[test]
fn a_signature_counts_only_after_its_key_was_approved() {
    let Some(local) = Local::start() else { return };
    let (id, file) = download(&local, "test");
    let minisig = local.dir.path().join("sig.minisig");
    std::fs::write(&minisig, UPSTREAM_SIGNATURE).unwrap();
    let minisig = minisig.to_str().unwrap();
    let verify = ["verify", &id, "--minisig", minisig];

    let (_, all) = run(local.downdeck(&["signing-key", "list"]));
    assert!(all.contains("no approved keys"), "{all}");
    let (_, all) = run(local.downdeck(&verify));
    assert!(all.contains("present, not verified"), "{all}");
    // Looking at a signature approves nothing.
    let (_, all) = run(local.downdeck(&["signing-key", "list"]));
    assert!(all.contains("no approved keys"), "{all}");

    let public = local.dir.path().join("key.pub");
    let text = format!("untrusted comment: minisign public key\n{UPSTREAM_KEY}\n");
    std::fs::write(&public, text).unwrap();
    let add = [
        "signing-key",
        "add",
        "Upstream",
        "--file",
        public.to_str().unwrap(),
    ];
    let (out, all) = run(local.downdeck(&add));
    assert!(out.status.success(), "{all}");
    let (_, all) = run(local.downdeck(&["signing-key", "list"]));
    assert!(
        all.contains("Upstream") && all.contains(UPSTREAM_KEY),
        "{all}"
    );
    let (out, all) = run(local.downdeck(&verify));
    assert!(out.status.success(), "{all}");
    assert!(
        all.contains("verified with the approved key `Upstream`"),
        "{all}"
    );
    assert!(all.contains("file:test"), "{all}");

    // A changed file fails, and the exit code says so.
    std::fs::write(&file, "tesT").unwrap();
    let (out, all) = run(local.downdeck(&verify));
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("FAILED"), "{all}");

    let (_, listed) = run(local.downdeck(&["--json", "signing-key", "list"]));
    let listed: serde_json::Value = serde_json::from_str(listed.trim()).expect("json");
    let key_id = listed["items"][0]["id"].as_str().expect("id").to_owned();
    let (out, all) = run(local.downdeck(&["signing-key", "remove", &key_id]));
    assert!(out.status.success(), "{all}");
    let (_, all) = run(local.downdeck(&["signing-key", "list"]));
    assert!(all.contains("no approved keys"), "{all}");
    for bad in ["", "RWQ", "not a key", &format!("{UPSTREAM_KEY}A")] {
        let (out, all) = run(local.downdeck(&["signing-key", "add", "x", bad]));
        assert!(!out.status.success(), "{bad:?}: {all}");
    }
}

/// `T51`: a receipt detects every later change, holds no secret, and trusts no other signer.
#[cfg(feature = "receipt")]
#[test]
fn a_receipt_detects_every_change_and_names_its_signer() {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
    use dm_protocol::{base64, receipt::Receipt};

    let Some(local) = Local::start() else { return };
    let (id, file) = download(&local, "content");
    let path = local.dir.path().join("a.downdeck-receipt.json");
    let path = path.to_str().unwrap();
    let export = ["receipt", "export", &id, path];
    let (out, all) = run(local.downdeck(&export));
    assert!(out.status.success(), "{all}");
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains(SENTINEL) && !text.contains('?') && !text.contains("#part"));

    // The second export must not replace the file.
    std::fs::write(path, "mine").unwrap();
    let (out, all) = run(local.downdeck(&export));
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("already exists"), "{all}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "mine");
    std::fs::write(path, &text).unwrap();

    // The Desktop app asks the daemon program, with these arguments. Its verdict must be the same.
    let own: Receipt = serde_json::from_str(&text).unwrap();
    let app_accepts = |receipt: &str, file: Option<&std::path::Path>, signer: &str| {
        let mut command = Command::new(daemon_bin());
        command.args(["verify-receipt", "--json"]);
        if let Some(file) = file {
            command.arg(format!("--file={}", file.display()));
        }
        command.args([&format!("--signer={signer}"), "--", receipt]);
        let out = command.output().unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["ok"], out.status.success(), "{report}");
        out.status.success()
    };

    let whole = ["receipt", "verify", path, "--file", file.to_str().unwrap()];
    let (out, all) = run(local.downdeck(&whole));
    assert!(out.status.success(), "{all}");
    assert!(app_accepts(path, Some(&file), &own.signer_pubkey_b64));
    assert!(all.contains("this installation"), "{all}");

    // Every field of the file is signed.
    let original: serde_json::Value = serde_json::from_str(&text).unwrap();
    let fields: Vec<String> = original.as_object().unwrap().keys().cloned().collect();
    assert!(fields.len() >= 11, "{fields:?}");
    let changed_path = local.dir.path().join("changed.json");
    for field in &fields {
        let mut changed = original.clone();
        changed[field] = match &original[field] {
            serde_json::Value::Number(n) => (n.as_u64().unwrap() + 1).into(),
            serde_json::Value::String(_) if field == "signature_status" => "verified".into(),
            serde_json::Value::String(s) => {
                let first = if s.starts_with('A') { 'B' } else { 'A' };
                format!("{first}{}", &s[1..]).into()
            }
            other => panic!("{field}: {other}"),
        };
        std::fs::write(&changed_path, changed.to_string()).unwrap();
        let (out, all) =
            run(local.downdeck(&["receipt", "verify", changed_path.to_str().unwrap()]));
        assert!(!out.status.success(), "{field}: {all}");
        assert!(all.contains("the receipt is not valid"), "{field}: {all}");
        assert!(!app_accepts(
            changed_path.to_str().unwrap(),
            None,
            &own.signer_pubkey_b64
        ));
    }

    // Another installation can sign anything; its receipt is intact but its signer is unknown.
    let pair = Ed25519KeyPair::generate().unwrap();
    let mut foreign: Receipt = serde_json::from_str(&text).unwrap();
    foreign.signer_pubkey_b64 = base64::encode(pair.public_key().as_ref());
    foreign.ed25519_signature_b64 =
        base64::encode(pair.sign(&foreign.signed_bytes().unwrap()).as_ref());
    std::fs::write(&changed_path, serde_json::to_string(&foreign).unwrap()).unwrap();
    let changed = changed_path.to_str().unwrap();
    let (out, all) = run(local.downdeck(&["receipt", "verify", changed]));
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("the signer is unknown"), "{all}");
    assert!(!app_accepts(changed, None, &own.signer_pubkey_b64));
    assert!(app_accepts(changed, None, &foreign.signer_pubkey_b64));
    let fingerprint = all
        .split("Key fingerprint: ")
        .nth(1)
        .and_then(|rest| rest.get(..64))
        .expect("fingerprint")
        .to_owned();
    assert!(fingerprint.chars().all(|c| c.is_ascii_hexdigit()), "{all}");
    let (out, all) = run(local.downdeck(&["receipt", "verify", changed, "--signer", &fingerprint]));
    assert!(out.status.success(), "{all}");
    let (out, all) = run(local.downdeck(&["receipt", "verify", path, "--signer", &fingerprint]));
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("not the one you named"), "{all}");

    // Same size, other content.
    std::fs::write(&file, "Content").unwrap();
    let (out, all) = run(local.downdeck(&whole));
    assert!(!out.status.success(), "{all}");
    assert!(all.contains("does not match the receipt"), "{all}");
    assert!(!app_accepts(path, Some(&file), &own.signer_pubkey_b64));
}
