//! Phase 6 Milestone 6.1 hostile suite (`tasks.md` item `1.11`), run against a REAL
//! `downdeck-daemon --features remote` process with a REAL TLS listener.
//!
//! Covered here (the in-process P1/P4/route-matrix proofs live in `dm-ipc/tests/remote_stack.rs`):
//! fail-closed startup refusals, TLS 1.0/1.1 refusal, plaintext-to-TLS-port refusal, a slow
//! handshake and a 300-connection flood that must not starve the daemon, `?token=` rejection that
//! never reaches the logs, remote SSRF (`SSRF_BLOCKED`), the destination jail (including a symlink
//! escape), key revocation over the local IPC, plaintext-override mode, and spoofed
//! `X-Forwarded-For` through the real listener.

#![cfg(feature = "remote")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::format_push_string,
    clippy::cast_precision_loss
)]

use std::net::{SocketAddr, TcpListener as StdListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{RemoteKeyCreateRequest, RemoteScope};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

// ---------------------------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------------------------

struct Pki {
    cert_path: PathBuf,
    key_path: PathBuf,
    cert_der: CertificateDer<'static>,
}

fn gen_pki(dir: &Path) -> Pki {
    let key_pair = rcgen::KeyPair::generate().expect("keypair");
    let params =
        rcgen::CertificateParams::new(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
            .expect("params");
    let cert = params.self_signed(&key_pair).expect("self-signed");
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, cert.pem()).expect("write cert");
    dm_platform::write_secret_file_user_only(&key_path, key_pair.serialize_pem().as_bytes())
        .expect("write key");
    Pki {
        cert_path,
        key_path,
        cert_der: cert.der().clone(),
    }
}

fn free_port() -> u16 {
    let l = StdListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").port()
}

fn daemon_bin() -> PathBuf {
    // `DOWNDECK_DAEMON_BIN` lets the S6.2 spike measure a `--profile dist` binary instead.
    std::env::var_os("DOWNDECK_DAEMON_BIN").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon")),
        PathBuf::from,
    )
}

/// Creates a key through the offline bootstrap subcommand; returns the full secret.
fn create_key_offline(portable: &Path, scope: &str) -> String {
    let out = Command::new(daemon_bin())
        .arg("--portable")
        .arg(portable)
        .args(["remote-key", "create", "--label", "t", "--scope", scope])
        .output()
        .expect("run remote-key create");
    assert!(
        out.status.success(),
        "remote-key create failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("utf8")
        .trim()
        .to_owned()
}

struct Daemon {
    child: Child,
    log: PathBuf,
    portable: PathBuf,
}

impl Daemon {
    fn spawn(portable: &Path, log: &Path, extra: &[String]) -> Self {
        let out = std::fs::File::create(log).expect("log file");
        let err = out.try_clone().expect("clone");
        let child = Command::new(daemon_bin())
            .arg("--portable")
            .arg(portable)
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("spawn daemon");
        Self {
            child,
            log: log.to_path_buf(),
            portable: portable.to_path_buf(),
        }
    }

    fn logs(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    async fn local_client(&self) -> IpcClient {
        let dirs = resolve_app_dirs(Some(&self.portable), None).expect("dirs");
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(c) = IpcClient::from_app_dirs(&dirs)
                && c.health().await.is_ok()
            {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        panic!("daemon never became healthy; logs:\n{}", self.logs());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tls_client(
    pki: &Pki,
    versions: Option<&[&'static rustls::SupportedProtocolVersion]>,
    alpn: &[&[u8]],
) -> TlsConnector {
    let mut roots = RootCertStore::empty();
    roots.add(pki.cert_der.clone()).expect("root");
    let builder = ClientConfig::builder_with_provider(Arc::new(default_provider()));
    let builder = match versions {
        Some(v) => builder.with_protocol_versions(v).expect("versions"),
        None => builder
            .with_safe_default_protocol_versions()
            .expect("defaults"),
    };
    let mut cfg = builder.with_root_certificates(roots).with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    TlsConnector::from(Arc::new(cfg))
}

#[derive(Debug)]
struct Resp {
    status: u16,
    headers: String,
    body: String,
}

async fn tls_request(
    pki: &Pki,
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Resp {
    let connector = tls_client(pki, None, &[b"http/1.1"]);
    let tcp = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("tcp");
    let mut tls = connector
        .connect(ServerName::try_from("localhost").expect("sni"), tcp)
        .await
        .expect("tls handshake");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    if let Some(b) = body {
        req.push_str(b);
    }
    tls.write_all(req.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(20), tls.read_to_end(&mut raw)).await;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // Tolerate chunked encoding for small JSON bodies.
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut out = String::new();
        let mut rest = body;
        while let Some((size_line, tail)) = rest.split_once("\r\n") {
            let size = usize::from_str_radix(size_line.trim(), 16).unwrap_or(0);
            if size == 0 || tail.len() < size {
                break;
            }
            out.push_str(&tail[..size]);
            rest = tail[size..].trim_start_matches("\r\n");
        }
        out
    } else {
        body.to_owned()
    };
    Resp {
        status,
        headers: head.to_owned(),
        body,
    }
}

async fn wait_tls_ready(pki: &Pki, port: u16, d: &Daemon) {
    let deadline = Instant::now() + Duration::from_secs(25);
    let connector = tls_client(pki, None, &[b"http/1.1"]);
    while Instant::now() < deadline {
        if let Ok(tcp) = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], port))).await
            && connector
                .connect(ServerName::try_from("localhost").expect("sni"), tcp)
                .await
                .is_ok()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    panic!("remote listener never became ready; logs:\n{}", d.logs());
}

struct Remote {
    _dir: TempDir,
    pki: Pki,
    port: u16,
    portable: PathBuf,
    root: PathBuf,
    key: String,
    daemon: Daemon,
}

async fn start_remote(scope: &str, extra: &[&str]) -> Remote {
    let dir = TempDir::new().expect("tempdir");
    let pki = gen_pki(dir.path());
    let portable = dir.path().join("portable");
    let root = dir.path().join("dest-root");
    let key = create_key_offline(&portable, scope);
    let port = free_port();
    let mut args = vec![
        "--listen-remote".to_owned(),
        format!("127.0.0.1:{port}"),
        "--tls-cert".to_owned(),
        pki.cert_path.to_string_lossy().into_owned(),
        "--tls-key".to_owned(),
        pki.key_path.to_string_lossy().into_owned(),
        "--public-origin".to_owned(),
        format!("https://localhost:{port}"),
        "--remote-dest-root".to_owned(),
        root.to_string_lossy().into_owned(),
    ];
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    let daemon = Daemon::spawn(&portable, &dir.path().join("daemon.log"), &args);
    wait_tls_ready(&pki, port, &daemon).await;
    Remote {
        _dir: dir,
        pki,
        port,
        portable,
        root: std::fs::canonicalize(&root).unwrap_or(root),
        key,
        daemon,
    }
}

fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

// ---------------------------------------------------------------------------------------------
// Fail-closed startup refusals
// ---------------------------------------------------------------------------------------------

fn run_to_exit(portable: &Path, args: &[String]) -> (std::process::ExitStatus, String) {
    let mut child = Command::new(daemon_bin())
        .arg("--portable")
        .arg(portable)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            let out = child.wait_with_output().expect("output");
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return (status, text);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let out = child.wait_with_output().expect("output");
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            panic!("daemon did not refuse to start (still running); output:\n{text}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn startup_refusals_exit_nonzero_and_name_the_offending_flag() {
    let dir = TempDir::new().expect("tempdir");
    let pki = gen_pki(dir.path());
    let portable = dir.path().join("portable");
    let _key = create_key_offline(&portable, "read");
    let port = free_port();
    let s = |v: &str| v.to_owned();
    let cert = pki.cert_path.to_string_lossy().into_owned();
    let keyp = pki.key_path.to_string_lossy().into_owned();

    // (args, flag that must be named)
    let cases: Vec<(Vec<String>, &str)> = vec![
        (
            vec![s("--listen-remote"), format!("0.0.0.0:{port}")],
            "--insecure-allow-plaintext-remote",
        ),
        (
            vec![s("--listen-remote"), format!("127.0.0.1:{port}")],
            "--trust-proxy",
        ),
        (
            vec![
                s("--listen-remote"),
                format!("0.0.0.0:{port}"),
                s("--trust-proxy"),
                s("--insecure-allow-plaintext-remote"),
            ],
            "--trusted-proxy-cidrs",
        ),
        (
            vec![
                s("--listen-remote"),
                format!("127.0.0.1:{port}"),
                s("--tls-cert"),
                cert.clone(),
            ],
            "--tls-key",
        ),
        (
            vec![s("--tls-cert"), cert.clone(), s("--tls-key"), keyp.clone()],
            "--listen-remote",
        ),
        (
            vec![
                s("--listen-remote"),
                format!("127.0.0.1:{port}"),
                s("--tls-cert"),
                cert.clone(),
                s("--tls-key"),
                keyp.clone(),
                s("--public-origin"),
                s("https://example.com/path"),
            ],
            "--public-origin",
        ),
        (vec![s("--base-path"), s("/downdeck")], "--listen-remote"),
        (vec![s("--cookie-suffix"), s("a")], "--listen-remote"),
    ];
    let serving = |flag: &str, value: &str| {
        vec![
            s("--listen-remote"),
            format!("127.0.0.1:{port}"),
            s("--tls-cert"),
            cert.clone(),
            s("--tls-key"),
            keyp.clone(),
            format!("{flag}={value}"),
        ]
    };
    let mut cases = cases;
    for bad in [
        "downdeck",
        "/downdeck/",
        "/a/../b",
        "/%64owndeck",
        "/downdeck?x",
        "/v1",
    ] {
        cases.push((serving("--base-path", bad), "--base-path"));
    }
    for bad in ["a b", "a;Domain=x", "12345678901234567"] {
        cases.push((serving("--cookie-suffix", bad), "--cookie-suffix"));
    }
    for (args, flag) in cases {
        let (status, text) = run_to_exit(&portable, &args);
        assert!(!status.success(), "must refuse: {args:?}");
        assert!(
            text.contains(flag),
            "refusal for {args:?} must name `{flag}`; output:\n{text}"
        );
    }

    // Invalid PEM (key is owner-only but garbage).
    let bad_key = dir.path().join("bad-key.pem");
    dm_platform::write_secret_file_user_only(
        &bad_key,
        b"-----BEGIN PRIVATE KEY-----\nnot base64!!\n-----END PRIVATE KEY-----\n",
    )
    .expect("write bad key");
    let (status, text) = run_to_exit(
        &portable,
        &[
            s("--listen-remote"),
            format!("127.0.0.1:{port}"),
            s("--tls-cert"),
            cert.clone(),
            s("--tls-key"),
            bad_key.to_string_lossy().into_owned(),
        ],
    );
    assert!(!status.success());
    assert!(
        text.contains("--tls-cert/--tls-key") || text.contains("--tls-key"),
        "{text}"
    );

    // Zero non-revoked API keys: there is no anonymous mode.
    let empty_portable = dir.path().join("portable-empty");
    let (status, text) = run_to_exit(
        &empty_portable,
        &[
            s("--listen-remote"),
            format!("127.0.0.1:{port}"),
            s("--tls-cert"),
            cert.clone(),
            s("--tls-key"),
            keyp.clone(),
        ],
    );
    assert!(!status.success());
    assert!(text.contains("no active API keys"), "{text}");
}

#[test]
fn group_or_world_readable_tls_key_is_refused() {
    let dir = TempDir::new().expect("tempdir");
    let pki = gen_pki(dir.path());
    let portable = dir.path().join("portable");
    let _key = create_key_offline(&portable, "read");
    let loose = dir.path().join("loose-key.pem");
    std::fs::copy(&pki.key_path, &loose).expect("copy key");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    }
    #[cfg(windows)]
    {
        // Grant `Everyone` (S-1-1-0) read access: the owner-only DACL check must now fail.
        let st = Command::new("icacls")
            .arg(&loose)
            .args(["/grant", "*S-1-1-0:R"])
            .stdout(Stdio::null())
            .status()
            .expect("icacls");
        assert!(st.success(), "icacls failed");
    }

    let port = free_port();
    let (status, text) = run_to_exit(
        &portable,
        &[
            "--listen-remote".to_owned(),
            format!("127.0.0.1:{port}"),
            "--tls-cert".to_owned(),
            pki.cert_path.to_string_lossy().into_owned(),
            "--tls-key".to_owned(),
            loose.to_string_lossy().into_owned(),
        ],
    );
    assert!(!status.success(), "a world-readable key must stop startup");
    assert!(
        text.contains("--tls-key") && text.contains("readable by other accounts"),
        "{text}"
    );
}

// ---------------------------------------------------------------------------------------------
// TLS behaviour
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn tls_listener_negotiates_alpn_and_refuses_tls10_tls11_and_plaintext() {
    let r = start_remote("read", &[]).await;
    let addr = SocketAddr::from(([127, 0, 0, 1], r.port));

    // Authenticated TLS 1.3 + 1.2 requests work; ALPN offers h2 and http/1.1.
    let resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[("Authorization", &bearer(&r.key))],
        None,
    )
    .await;
    assert_eq!(resp.status, 200, "{resp:?}");
    assert!(
        !resp.body.contains("\"insecure\":true"),
        "TLS mode must not report insecure: {}",
        resp.body
    );

    let h2 = tls_client(&r.pki, None, &[b"h2", b"http/1.1"])
        .connect(
            ServerName::try_from("localhost").unwrap(),
            TcpStream::connect(addr).await.unwrap(),
        )
        .await
        .expect("h2 handshake");
    assert_eq!(
        h2.get_ref().1.alpn_protocol(),
        Some(b"h2".as_slice()),
        "ALPN must prefer h2"
    );
    let h1 = tls_client(&r.pki, None, &[b"http/1.1"])
        .connect(
            ServerName::try_from("localhost").unwrap(),
            TcpStream::connect(addr).await.unwrap(),
        )
        .await
        .expect("h1 handshake");
    assert_eq!(h1.get_ref().1.alpn_protocol(), Some(b"http/1.1".as_slice()));
    let t12 = tls_client(&r.pki, Some(&[&rustls::version::TLS12]), &[b"http/1.1"])
        .connect(
            ServerName::try_from("localhost").unwrap(),
            TcpStream::connect(addr).await.unwrap(),
        )
        .await
        .expect("TLS 1.2 is still allowed");
    assert_eq!(
        t12.get_ref().1.protocol_version(),
        Some(rustls::ProtocolVersion::TLSv1_2)
    );

    // U12: a TLS 1.0 / 1.1 ClientHello is answered with an alert (or a close), never a ServerHello.
    for (legacy, label) in [(0x0301u16, "TLS 1.0"), (0x0302u16, "TLS 1.1")] {
        let mut hello = Vec::new();
        let mut body = Vec::new();
        body.extend_from_slice(&legacy.to_be_bytes()); // client_version
        body.extend_from_slice(&[0x42; 32]); // random
        body.push(0); // session id
        body.extend_from_slice(&4u16.to_be_bytes()); // cipher suites: AES128-SHA, AES256-SHA
        body.extend_from_slice(&[0x00, 0x2f, 0x00, 0x35]);
        body.extend_from_slice(&[1, 0]); // null compression
        let mut hs = vec![0x01];
        let body_len = u16::try_from(body.len())
            .expect("hello length")
            .to_be_bytes();
        hs.extend_from_slice(&[0, body_len[0], body_len[1]]);
        hs.extend_from_slice(&body);
        hello.extend_from_slice(&[0x16, 0x03, 0x01]);
        hello.extend_from_slice(
            &u16::try_from(hs.len())
                .expect("record length")
                .to_be_bytes(),
        );
        hello.extend_from_slice(&hs);
        let mut s = TcpStream::connect(addr).await.expect("tcp");
        s.write_all(&hello).await.expect("write hello");
        let mut buf = [0u8; 64];
        let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf))
            .await
            .expect("timeout")
            .unwrap_or(0);
        assert!(
            n == 0 || buf[0] == 0x15,
            "{label}: server answered with record type {:#x} instead of an alert / close",
            buf[0]
        );
    }

    // Plain HTTP to the TLS port never yields an HTTP response.
    let mut s = TcpStream::connect(addr).await.expect("tcp");
    s.write_all(b"GET /v1/health HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .expect("write");
    let mut buf = [0u8; 256];
    let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf))
        .await
        .expect("timeout")
        .unwrap_or(0);
    assert!(
        !String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/"),
        "plaintext HTTP answered on the TLS port"
    );
}

#[tokio::test]
async fn slow_handshakes_and_a_connection_flood_do_not_starve_the_daemon() {
    let r = start_remote("read", &[]).await;
    let local = r.daemon.local_client().await;
    let addr = SocketAddr::from(([127, 0, 0, 1], r.port));

    // 300 silent connections (never complete a handshake) from a second loopback address.
    #[cfg(not(target_os = "macos"))]
    let flood_src = Some("127.0.0.2");
    #[cfg(target_os = "macos")]
    let flood_src: Option<&str> = None;
    let mut held = Vec::new();
    for _ in 0..300 {
        let sock = tokio::net::TcpSocket::new_v4().expect("socket");
        if let Some(src) = flood_src {
            sock.bind(SocketAddr::new(src.parse().unwrap(), 0))
                .expect("bind src");
        }
        if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(2), sock.connect(addr)).await {
            held.push(s);
        }
    }
    assert!(held.len() >= 64, "flood did not connect: {}", held.len());

    // Local IPC stays responsive, and so does the remote listener for a different client.
    let started = Instant::now();
    for _ in 0..20 {
        local.health().await.expect("local health under flood");
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "local IPC slowed to {:?}",
        started.elapsed()
    );
    if flood_src.is_some() {
        let t = Instant::now();
        let resp = tls_request(
            &r.pki,
            r.port,
            "GET",
            "/v1/health",
            &[("Authorization", &bearer(&r.key))],
            None,
        )
        .await;
        assert_eq!(resp.status, 200, "remote health during flood: {resp:?}");
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "remote health took {:?}",
            t.elapsed()
        );
    }

    // A connection that never finishes its handshake is dropped by the 10 s timeout.
    let mut slow = TcpStream::connect(addr).await.expect("slow tcp");
    slow.write_all(&[0x16, 0x03, 0x01])
        .await
        .expect("partial record header");
    let mut buf = [0u8; 8];
    let res = tokio::time::timeout(Duration::from_secs(20), slow.read(&mut buf)).await;
    assert!(
        res.is_ok(),
        "server never closed the slow handshake within 20 s"
    );
    drop(held);
}

// ---------------------------------------------------------------------------------------------
// URL secrets, SSRF, destination jail, revocation, spoofed XFF
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn url_secrets_are_rejected_and_never_logged() {
    let r = start_remote("read", &[]).await;
    let secret = "URLSECRET_must_not_be_logged_8c1f";
    for q in [
        format!("/v1/health?token={secret}"),
        format!("/v1/health?key={secret}"),
    ] {
        let resp = tls_request(
            &r.pki,
            r.port,
            "GET",
            &q,
            &[("Authorization", &bearer(&r.key))],
            None,
        )
        .await;
        assert_eq!(resp.status, 400, "{q}: {resp:?}");
        assert!(!resp.body.contains(secret));
    }
    // Stop the daemon and scan everything it could have written.
    let log = r.daemon.logs();
    assert!(
        !log.contains(secret),
        "secret leaked into daemon output:\n{log}"
    );
    let dirs = resolve_app_dirs(Some(&r.portable), None).expect("dirs");
    let mut scanned = 0;
    for dir in [dirs.logs_dir.clone(), dirs.db_dir.clone()] {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                if let Ok(bytes) = std::fs::read(e.path()) {
                    scanned += 1;
                    assert!(
                        !String::from_utf8_lossy(&bytes).contains(secret),
                        "leaked into {}",
                        e.path().display()
                    );
                }
            }
        }
    }
    assert!(scanned > 0, "expected to scan at least one daemon file");
}

#[tokio::test]
async fn remote_enqueue_is_ssrf_blocked_and_confined_to_the_destination_jail() {
    let r = start_remote("control", &[]).await;
    let auth = bearer(&r.key);
    let post = |body: String| {
        let auth = auth.clone();
        let pki = &r.pki;
        let port = r.port;
        async move {
            tls_request(
                pki,
                port,
                "POST",
                "/v1/downloads",
                &[
                    ("Authorization", &auth),
                    ("Content-Type", "application/json"),
                ],
                Some(&body),
            )
            .await
        }
    };

    // allow_private_network is forced to false for every remote caller, even when requested.
    for url in [
        "http://127.0.0.1:9/x.bin",
        "http://169.254.169.254/latest/meta-data",
        "http://10.0.0.1/x.bin",
    ] {
        let resp =
            post(serde_json::json!({ "url": url, "allow_private_network": true }).to_string())
                .await;
        assert_eq!(resp.status, 400, "{url}: {resp:?}");
        assert!(resp.body.contains("SSRF_BLOCKED"), "{url}: {}", resp.body);
    }

    // Destination outside the jail root is refused before anything is created.
    let outside = r.root.parent().expect("parent").join("outside-jail");
    let resp = post(
        serde_json::json!({ "url": "https://example.com/a.bin", "dest_dir": outside.to_string_lossy() }).to_string(),
    )
    .await;
    assert_eq!(resp.status, 400, "{resp:?}");
    assert!(resp.body.contains("DEST_OUTSIDE_ROOT"), "{}", resp.body);
    assert!(!outside.exists());

    // A link inside the root that points outside it must not smuggle files out.
    let secret_target = r.root.parent().expect("parent").join("escape-target");
    std::fs::create_dir_all(&secret_target).expect("target");
    std::fs::create_dir_all(&r.root).expect("root");
    let link = r.root.join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret_target, &link).expect("symlink");
    #[cfg(windows)]
    {
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&secret_target)
            .stdout(Stdio::null())
            .status()
            .expect("mklink");
        assert!(st.success(), "mklink /J failed");
    }
    let resp = post(
        serde_json::json!({
            "url": "https://example.com/a.bin",
            "dest_dir": link.join("sub").to_string_lossy(),
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        resp.status, 400,
        "symlink/junction escape must be refused: {resp:?}"
    );
    assert!(
        std::fs::read_dir(&secret_target).map_or(0, Iterator::count) == 0,
        "nothing may be created outside the jail"
    );
}

#[tokio::test]
async fn remote_callers_cannot_reach_around_the_jail_or_into_private_networks() {
    let r = start_remote("admin", &["--remote-admin"]).await;
    let auth = bearer(&r.key);
    // Stands in for an internal service: nothing remote may ever connect to it.
    let internal = StdListener::bind("127.0.0.1:0").expect("bind");
    internal.set_nonblocking(true).expect("nonblocking");
    let inner = internal.local_addr().expect("addr");
    let outside = r.root.parent().expect("parent").join("escaped.mp4");

    let cases = [
        (
            "/v1/media/enqueue",
            serde_json::json!({ "url": "https://example.com/v", "filename": outside }),
            400,
            "DEST_OUTSIDE_ROOT",
        ),
        (
            "/v1/media/enqueue",
            serde_json::json!({ "url": "https://example.com/v", "filename": "../escaped.mp4" }),
            400,
            "DEST_OUTSIDE_ROOT",
        ),
        (
            "/v1/media/enqueue",
            serde_json::json!({ "url": "https://example.com/v", "dest_dir": "%(n|..)s/x" }),
            400,
            "DEST_OUTSIDE_ROOT",
        ),
        (
            "/v1/media/enqueue",
            serde_json::json!({ "url": format!("http://{inner}/v") }),
            400,
            "SSRF_BLOCKED",
        ),
        (
            "/v1/media/enqueue",
            serde_json::json!({ "url": "http://169.254.169.254/latest/meta-data" }),
            400,
            "SSRF_BLOCKED",
        ),
        (
            "/v1/media/inspect",
            serde_json::json!({ "url": format!("http://{inner}/x.m3u8"), "allow_private_network": true }),
            400,
            "SSRF_BLOCKED",
        ),
        (
            "/v1/downloads",
            serde_json::json!({
                "url": "http://example.com/a.bin",
                "proxy": { "scheme": "http", "host": "127.0.0.1", "port": inner.port() },
            }),
            400,
            "SSRF_BLOCKED",
        ),
        (
            "/v1/downloads",
            serde_json::json!({ "url": "ftps://user@example.com/a.bin" }),
            403,
            "added locally",
        ),
        (
            "/v1/downloads",
            serde_json::json!({ "url": "FTP://user@example.com/a.bin" }),
            403,
            "added locally",
        ),
        (
            "/v1/downloads",
            serde_json::json!({ "url": "sftp://user@example.com/a.bin" }),
            403,
            "added locally",
        ),
        (
            "/v1/downloads",
            serde_json::json!({ "url": "s3://bucket/a.bin" }),
            403,
            "added locally",
        ),
        (
            "/v1/downloads",
            serde_json::json!({ "url": "hf://owner/repo/a.bin" }),
            403,
            "added locally",
        ),
        (
            "/v1/downloads",
            serde_json::json!({ "url": "gh://owner/repo/releases/latest/a.bin" }),
            403,
            "added locally",
        ),
    ];
    for (path, body, status, marker) in cases {
        let body = body.to_string();
        let resp = tls_request(
            &r.pki,
            r.port,
            "POST",
            path,
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            Some(&body),
        )
        .await;
        assert_eq!(resp.status, status, "{path} {body}: {resp:?}");
        assert!(resp.body.contains(marker), "{path} {body}: {}", resp.body);
    }
    assert!(!outside.exists(), "nothing may be written outside the jail");
    assert!(
        internal.accept().is_err(),
        "no remote request may reach the internal listener"
    );
}

/// Serves one small file to any request, so a local download can finish.
fn serve_small_file() -> SocketAddr {
    use std::io::{Read as _, Write as _};
    let listener = StdListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut head = [0u8; 4096];
            let n = stream.read(&mut head).unwrap_or(0);
            let body = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            if !head[..n].starts_with(b"HEAD") {
                let _ = stream.write_all(body);
            }
        }
    });
    addr
}

#[tokio::test]
async fn remote_callers_cannot_act_on_a_local_job_outside_the_jail() {
    let r = start_remote("admin", &["--remote-admin"]).await;
    let auth = bearer(&r.key);
    let local = r.daemon.local_client().await;
    let outside = r.root.parent().expect("parent").join("outside");
    let server = serve_small_file();
    let enqueue = serde_json::from_value(serde_json::json!({
        "url": format!("http://{server}/a.zip"),
        "dest_dir": outside,
        "allow_private_network": true,
    }))
    .expect("request");
    let id = local.enqueue(&enqueue).await.expect("enqueue").id;
    let deadline = Instant::now() + Duration::from_secs(30);
    while local.get_download(&id).await.expect("get").summary.state
        != dm_protocol::v1::DownloadState::Completed
    {
        assert!(Instant::now() < deadline, "local download did not finish");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let send = async |method: &str, path: &str, body: Option<String>| {
        tls_request(
            &r.pki,
            r.port,
            method,
            path,
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            body.as_deref(),
        )
        .await
    };
    let base = format!("/v1/downloads/{id}");
    for (action, body) in [
        ("extract", r#"{"delete_archive":true}"#),
        ("refresh", r#"{"new_url":"http://example.com/a.zip"}"#),
        ("cancel", r#"{"delete_partial":true}"#),
    ] {
        let resp = send("POST", &format!("{base}/{action}"), Some(body.to_owned())).await;
        assert_eq!(resp.status, 400, "{action}: {resp:?}");
        assert!(
            resp.body.contains("DEST_OUTSIDE_ROOT"),
            "{action}: {resp:?}"
        );
    }
    let resp = send("DELETE", &format!("{base}?delete_file=true"), None).await;
    assert_eq!(resp.status, 403, "{resp:?}");
    assert!(outside.join("a.zip").is_file(), "the local file is intact");

    // A relative folder means the daemon's working directory, not the root, so it is outside too.
    let relative = serde_json::from_value(serde_json::json!({
        "url": format!("http://{server}/b.zip"),
        "dest_dir": "relative-folder",
        "allow_private_network": true,
        "start_paused": true,
    }))
    .expect("request");
    let id = local.enqueue(&relative).await.expect("enqueue").id;
    for (action, body) in [
        ("refresh", r#"{"new_url":"http://example.com/b.zip"}"#),
        ("resume", r#"{"restart_from_zero":true}"#),
        ("cancel", r#"{"delete_partial":true}"#),
    ] {
        let path = format!("/v1/downloads/{id}/{action}");
        let resp = send("POST", &path, Some(body.to_owned())).await;
        assert_eq!(resp.status, 400, "{action}: {resp:?}");
    }
    let resp = send(
        "DELETE",
        &format!("/v1/downloads/{id}?delete_file=true"),
        None,
    )
    .await;
    assert_eq!(resp.status, 403, "{resp:?}");

    // Choosing which program runs and pinning a host key are not served remotely at all.
    for path in [
        "/v1/sidecars/yt-dlp/install",
        "/v1/sidecars/yt-dlp/approve-path",
        "/v1/sidecars/yt-dlp/check-update",
        "/v1/sidecars/yt-dlp/rollback",
        "/v1/sidecars/deno/check-update",
        "/v1/sidecars/deno/rollback",
        "/v1/sftp/approve-host-key",
    ] {
        let resp = send("POST", path, Some("{}".to_owned())).await;
        assert_eq!(resp.status, 404, "{path}: {resp:?}");
    }

    // A remote settings update cannot choose a program to run.
    let before = send("GET", "/v1/postproc/settings", None).await;
    let before: serde_json::Value = serde_json::from_str(&before.body).expect("settings");
    let mut wanted = before["settings"].clone();
    wanted["hook"] = serde_json::json!({ "enabled": true, "executable": "evil" });
    wanted["av"]["enabled"] = serde_json::json!(true);
    wanted["webhooks"] =
        serde_json::json!([{ "name": "x", "enabled": true, "template": "discord" }]);
    let resp = send("PUT", "/v1/postproc/settings", Some(wanted.to_string())).await;
    assert_eq!(resp.status, 200, "{resp:?}");
    let after: serde_json::Value = serde_json::from_str(&resp.body).expect("settings");
    assert_eq!(after["settings"]["hook"], before["settings"]["hook"]);
    assert_eq!(after["settings"]["av"], before["settings"]["av"]);
    assert_eq!(
        after["settings"]["webhooks"],
        before["settings"]["webhooks"]
    );
}

#[tokio::test]
async fn revoking_over_local_ipc_cuts_remote_access_immediately() {
    let r = start_remote("read", &[]).await;
    let local = r.daemon.local_client().await;
    let created = local
        .remote_key_create(&RemoteKeyCreateRequest {
            label: "phone".into(),
            scope: RemoteScope::Read,
        })
        .await
        .expect("create over local IPC");
    let key = created.key.expose_secret().clone();
    let listed = local.remote_key_list().await.expect("list");
    assert!(listed.items.iter().any(|k| k.id8 == created.id8));
    assert!(
        !serde_json::to_string(&listed).unwrap().contains(&key),
        "list must never contain secrets"
    );

    for _ in 0..2 {
        let resp = tls_request(
            &r.pki,
            r.port,
            "GET",
            "/v1/health",
            &[("Authorization", &bearer(&key))],
            None,
        )
        .await;
        assert_eq!(resp.status, 200);
    }
    // The key-management routes do not exist remotely.
    let resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/remote/keys",
        &[("Authorization", &bearer(&r.key))],
        None,
    )
    .await;
    assert_eq!(resp.status, 404);

    local.remote_key_revoke(&created.id8).await.expect("revoke");
    let resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[("Authorization", &bearer(&key))],
        None,
    )
    .await;
    assert_eq!(
        resp.status, 401,
        "revocation must take effect immediately (cache evicted)"
    );
    assert!(resp.body.contains("UNAUTHORIZED"));
}

/// Pulls `name=value` of the first `Set-Cookie` field out of a raw response head.
fn set_cookie_pair(head: &str) -> String {
    head.lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("set-cookie")
                .then(|| v.trim().split(';').next().unwrap_or("").to_owned())
        })
        .expect("Set-Cookie header")
}

/// Audit fix (M6.2 Part A.2): the local IPC router and the remote listener share the exact same
/// `Arc<RemoteState>`, so a revoke over local IPC kills BOTH the verified-key cache entry AND every
/// live cookie session of that key - the very next remote call fails with 401.
#[tokio::test]
async fn local_revoke_kills_cached_bearer_and_live_cookie_session_on_the_next_request() {
    let r = start_remote("read", &[]).await;
    let local = r.daemon.local_client().await;
    let created = local
        .remote_key_create(&RemoteKeyCreateRequest {
            label: "browser".into(),
            scope: RemoteScope::Read,
        })
        .await
        .expect("create over local IPC");
    let key = created.key.expose_secret().clone();
    let origin = format!("https://localhost:{}", r.port);

    // (1) Bearer call populates the verified-key cache.
    let resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[("Authorization", &bearer(&key))],
        None,
    )
    .await;
    assert_eq!(resp.status, 200, "bearer: {resp:?}");

    // (2) Cookie login creates a live `__Host-downdeck_session`.
    let body = serde_json::json!({ "key": key }).to_string();
    let login = tls_request(
        &r.pki,
        r.port,
        "POST",
        "/v1/auth/session",
        &[("Origin", &origin), ("Content-Type", "application/json")],
        Some(&body),
    )
    .await;
    assert_eq!(login.status, 200, "login: {login:?}");
    let cookie = set_cookie_pair(&login.headers);
    assert!(cookie.starts_with("__Host-downdeck_session="), "{cookie}");

    // (3) Cookie alone works, including as an HTTP/2-style split `Cookie:` field set.
    for headers in [
        vec![("Cookie", cookie.as_str())],
        vec![("Cookie", "theme=dark"), ("Cookie", cookie.as_str())],
    ] {
        let resp = tls_request(&r.pki, r.port, "GET", "/v1/health", &headers, None).await;
        assert_eq!(resp.status, 200, "cookie session before revoke: {resp:?}");
    }

    // (4) Revoke over the LOCAL router.
    local.remote_key_revoke(&created.id8).await.expect("revoke");

    // (5) Both credentials die on the very next request.
    let bearer_resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[("Authorization", &bearer(&key))],
        None,
    )
    .await;
    assert_eq!(bearer_resp.status, 401, "cached bearer: {bearer_resp:?}");
    let cookie_resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(cookie_resp.status, 401, "live cookie: {cookie_resp:?}");
    // The two credentials together (cookie + bearer) are also refused, and a fresh login fails.
    let both = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[("Authorization", &bearer(&key)), ("Cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(both.status, 401, "bearer + cookie: {both:?}");
    let relogin = tls_request(
        &r.pki,
        r.port,
        "POST",
        "/v1/auth/session",
        &[("Origin", &origin), ("Content-Type", "application/json")],
        Some(&body),
    )
    .await;
    assert_eq!(relogin.status, 401, "relogin with revoked key: {relogin:?}");
}

#[tokio::test]
async fn spoofed_forwarded_for_cannot_evade_the_lockout_through_the_real_listener() {
    let r = start_remote("read", &[]).await;
    for i in 0..11 {
        let guess = format!("ddk_{:0>8}_{}", "abcdefgh", "A".repeat(43));
        let spoof = format!("203.0.113.{i}");
        let resp = tls_request(
            &r.pki,
            r.port,
            "GET",
            "/v1/health",
            &[
                ("Authorization", &bearer(&guess)),
                ("X-Forwarded-For", &spoof),
            ],
            None,
        )
        .await;
        assert_eq!(resp.status, 401, "attempt {i}: {resp:?}");
    }
    let resp = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/health",
        &[
            ("Authorization", &bearer(&r.key)),
            ("X-Forwarded-For", "198.51.100.77"),
        ],
        None,
    )
    .await;
    assert_eq!(
        resp.status, 429,
        "forwarded headers are ignored without --trust-proxy: {resp:?}"
    );
    assert!(resp.headers.to_ascii_lowercase().contains("retry-after"));
}

// ---------------------------------------------------------------------------------------------
// Plaintext override mode
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn plaintext_override_reports_insecure_warns_and_disables_cookie_login() {
    let dir = TempDir::new().expect("tempdir");
    let portable = dir.path().join("portable");
    let key = create_key_offline(&portable, "read");
    let port = free_port();
    let args = vec![
        "--listen-remote".to_owned(),
        format!("0.0.0.0:{port}"),
        "--insecure-allow-plaintext-remote".to_owned(),
        "--public-origin".to_owned(),
        "https://example.com".to_owned(),
    ];
    let daemon = Daemon::spawn(&portable, &dir.path().join("daemon.log"), &args);
    let local = daemon.local_client().await;
    assert!(
        local.health().await.expect("health").insecure,
        "HealthResponse.insecure must be true"
    );

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let plain = |method: &'static str,
                 path: &'static str,
                 headers: String,
                 body: Option<String>| async move {
        let mut s = TcpStream::connect(addr).await.expect("tcp");
        let mut req =
            format!("{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{headers}");
        if let Some(b) = &body {
            req.push_str(&format!("Content-Length: {}\r\n", b.len()));
        }
        req.push_str("\r\n");
        if let Some(b) = body {
            req.push_str(&b);
        }
        s.write_all(req.as_bytes()).await.expect("write");
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(15), s.read_to_end(&mut out)).await;
        String::from_utf8_lossy(&out).into_owned()
    };
    // Wait for the listener, then probe.
    let deadline = Instant::now() + Duration::from_secs(20);
    let health = loop {
        let text = plain(
            "GET",
            "/v1/health",
            format!("Authorization: Bearer {key}\r\n"),
            None,
        )
        .await;
        if text.starts_with("HTTP/1.1 200") {
            break text;
        }
        assert!(
            Instant::now() < deadline,
            "plaintext listener never answered:\n{text}\nlogs:\n{}",
            daemon.logs()
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    };
    assert!(health.contains("\"insecure\":true"), "{health}");

    let login = plain(
        "POST",
        "/v1/auth/session",
        "Origin: https://example.com\r\nContent-Type: application/json\r\nX-Forwarded-Proto: https\r\n".to_owned(),
        Some(serde_json::json!({ "key": key }).to_string()),
    )
    .await;
    assert!(login.starts_with("HTTP/1.1 403"), "{login}");
    assert!(login.contains("cookie_login_disabled"), "{login}");
    assert!(
        daemon.logs().to_ascii_lowercase().contains("insecure"),
        "a loud warning must be logged:\n{}",
        daemon.logs()
    );
}

// ---------------------------------------------------------------------------------------------
// Spike S6.2: idle memory of a remote-enabled daemon with 0 and 64 cookie sessions
// (`DOWNDECK_DAEMON_BIN=<dist downdeck-daemon> cargo test -p dm-daemon --features remote --test
//  m61_remote_security -- --ignored --nocapture s62`)
// ---------------------------------------------------------------------------------------------

/// `(working_set_or_rss_bytes, private_bytes)` of `pid`; private is `0` where not available.
fn process_memory(pid: u32) -> (u64, u64) {
    #[cfg(windows)]
    {
        let script =
            format!("$p = Get-Process -Id {pid}; \"$($p.WorkingSet64) $($p.PrivateMemorySize64)\"");
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .expect("powershell");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut it = text
            .split_whitespace()
            .map(|v| v.parse::<u64>().unwrap_or(0));
        (it.next().unwrap_or(0), it.next().unwrap_or(0))
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        let kb = |key: &str| {
            status
                .lines()
                .find(|l| l.starts_with(key))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024
        };
        (kb("VmRSS:"), kb("RssAnon:"))
    }
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        let kb: u64 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
        (kb * 1024, 0)
    }
}

async fn median_memory(pid: u32) -> (u64, u64) {
    let mut ws = Vec::new();
    let mut private = Vec::new();
    for _ in 0..5 {
        let (a, b) = process_memory(pid);
        ws.push(a);
        private.push(b);
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    ws.sort_unstable();
    private.sort_unstable();
    (ws[2], private[2])
}

#[tokio::test]
#[ignore = "spike S6.2: prints idle memory of a remote-enabled daemon"]
async fn s62_idle_memory_with_zero_and_sixty_four_sessions() {
    let r = start_remote("read", &[]).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let pid = r.daemon.child.id();
    let (ws0, priv0) = median_memory(pid).await;
    println!(
        "S6.2 0 sessions : working set/RSS {:.2} MB, private {:.2} MB",
        ws0 as f64 / 1e6,
        priv0 as f64 / 1e6
    );

    let origin = format!("https://localhost:{}", r.port);
    for i in 0..64 {
        let body = serde_json::json!({ "key": r.key }).to_string();
        let resp = tls_request(
            &r.pki,
            r.port,
            "POST",
            "/v1/auth/session",
            &[("Origin", &origin), ("Content-Type", "application/json")],
            Some(&body),
        )
        .await;
        assert_eq!(resp.status, 200, "login {i}: {resp:?}");
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (ws64, priv64) = median_memory(pid).await;
    println!(
        "S6.2 64 sessions: working set/RSS {:.2} MB, private {:.2} MB",
        ws64 as f64 / 1e6,
        priv64 as f64 / 1e6
    );
    assert!(
        ws0 < 30_000_000 && ws64 < 30_000_000,
        "idle memory budget (< 30 MB) exceeded"
    );
}

/// Phase 6 M6.3: the real daemon serves the embedded Web UI only when built with `web-ui`.
#[tokio::test]
async fn web_ui_is_served_only_by_a_web_ui_build_with_the_locked_csp() {
    let r = start_remote("read", &[]).await;
    let resp = tls_request(&r.pki, r.port, "GET", "/", &[], None).await;
    #[cfg(feature = "web-ui")]
    {
        assert_eq!(resp.status, 200, "{resp:?}");
        assert!(
            resp.headers.contains("default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"),
            "{}",
            resp.headers
        );
        assert!(resp.body.contains("<div id=\"app\">"));
        // The API is still deny-by-default behind it.
        let health = tls_request(&r.pki, r.port, "GET", "/v1/health", &[], None).await;
        assert_eq!(health.status, 401);
    }
    #[cfg(not(feature = "web-ui"))]
    {
        assert_eq!(
            resp.status, 404,
            "default daemon must serve no UI: {resp:?}"
        );
        assert!(!resp.body.contains("<div id=\"app\">"));
    }
}

/// `RF-2`: the remote rules of the native stream routes (Phase 7). Each request is refused before
/// anything is fetched or created.
#[tokio::test]
async fn remote_stream_requests_get_the_same_jail_and_network_rules() {
    let r = start_remote("control", &[]).await;
    let auth = bearer(&r.key);
    let post = |path: &'static str, body: serde_json::Value| {
        let auth = auth.clone();
        let pki = &r.pki;
        let port = r.port;
        async move {
            tls_request(
                pki,
                port,
                "POST",
                path,
                &[
                    ("Authorization", &auth),
                    ("Content-Type", "application/json"),
                ],
                Some(&body.to_string()),
            )
            .await
        }
    };
    let public = "https://example.com/v.m3u8";
    let outside = r.root.parent().expect("parent").join("outside-jail");
    let target = r.root.parent().expect("parent").join("escape-target");
    std::fs::create_dir_all(&target).expect("target");
    std::fs::create_dir_all(&r.root).expect("root");
    let link = r.root.join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    #[cfg(windows)]
    {
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .stdout(Stdio::null())
            .status()
            .expect("mklink");
        assert!(st.success(), "mklink /J failed");
    }

    // A private address is refused even when the caller asks to allow it.
    for url in ["http://127.0.0.1:9/v.m3u8", "http://10.0.0.1/v.mpd"] {
        for path in ["/v1/streams", "/v1/streams/inspect"] {
            let resp = post(
                path,
                serde_json::json!({ "url": url, "allow_private_network": true }),
            )
            .await;
            assert_eq!(resp.status, 400, "{path} {url}: {resp:?}");
            assert!(resp.body.contains("SSRF_BLOCKED"), "{}", resp.body);
        }
    }
    let proxy = serde_json::json!({ "scheme": "http", "host": "127.0.0.1", "port": 9 });
    for path in ["/v1/streams", "/v1/streams/inspect"] {
        let resp = post(path, serde_json::json!({ "url": public, "proxy": proxy })).await;
        assert_eq!(resp.status, 400, "{path}: {resp:?}");
        assert!(resp.body.contains("proxy"), "{}", resp.body);
    }
    for dir in [outside.clone(), link.join("sub")] {
        let resp = post(
            "/v1/streams",
            serde_json::json!({ "url": public, "dest_dir": dir.to_string_lossy() }),
        )
        .await;
        assert_eq!(resp.status, 400, "{}: {resp:?}", dir.display());
        assert!(resp.body.contains("DEST_OUTSIDE_ROOT"), "{}", resp.body);
    }
    let resp = post(
        "/v1/streams",
        serde_json::json!({ "url": public, "filename": "../out.mp4" }),
    )
    .await;
    assert_eq!(resp.status, 400, "{resp:?}");

    let many: std::collections::BTreeMap<String, String> = (0..33)
        .map(|i| (format!("X-{i}"), "v".to_owned()))
        .collect();
    for headers in [
        serde_json::json!({ "Host": "internal" }),
        serde_json::json!(many),
    ] {
        for path in ["/v1/streams", "/v1/streams/inspect"] {
            let resp = post(
                path,
                serde_json::json!({ "url": public, "headers": headers }),
            )
            .await;
            assert_eq!(resp.status, 400, "{path}: {resp:?}");
        }
    }
    // An unknown field is `400`, and its value is not quoted back.
    let resp = post(
        "/v1/streams",
        serde_json::json!({ "url": public, "cookie_jar": "SECRETVALUE" }),
    )
    .await;
    assert_eq!(resp.status, 400, "{resp:?}");
    assert!(!resp.body.contains("SECRETVALUE"), "{}", resp.body);

    assert!(!outside.exists());
    assert_eq!(std::fs::read_dir(&target).map_or(0, Iterator::count), 0);
    let list = tls_request(
        &r.pki,
        r.port,
        "GET",
        "/v1/downloads",
        &[("Authorization", &auth)],
        None,
    )
    .await;
    assert!(list.body.contains("\"items\":[]"), "{}", list.body);

    // The routes need the `control` scope.
    let reader = start_remote("read", &[]).await;
    let auth = bearer(&reader.key);
    for path in ["/v1/streams", "/v1/streams/inspect"] {
        let resp = tls_request(
            &reader.pki,
            reader.port,
            "POST",
            path,
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            Some(r#"{"url":"https://example.com/v.m3u8"}"#),
        )
        .await;
        assert_eq!(resp.status, 403, "{path}: {resp:?}");
    }
}
