//! Phase 6 M6.2 (`2.1`/`2.2`): the HTTPS + WSS remote client and the `P7` `--pin-sha256` verifier,
//! exercised end to end against the real M6.1 `RemoteListener` (TLS, ALPN, P1 auth, policy table).

#![cfg(all(feature = "remote", feature = "remote-client"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::similar_names
)]

mod common;

use std::net::{SocketAddr, TcpListener as StdListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::MockDaemon;
use dm_ipc::remote::cidr::Cidr;
use dm_ipc::remote::config::RemoteConfig;
use dm_ipc::remote::keys::{generate_key, hash_secret, parse_key};
use dm_ipc::remote::{RemoteListener, RemoteState, load_server_config, serve_remote};
use dm_ipc::remote_tls::{LeafPin, PinnedLeafCertVerifier, TlsPolicy, parse_validity};
use dm_ipc::{DaemonService, IpcClient, IpcError, RemoteKeyRecord};
use dm_protocol::Redacted;
use dm_protocol::v1::{DownloadEvent, DownloadState, EnqueueRequest, ListFilter, RemoteScope};
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, ServerConfig};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------------------------
// PKI
// ---------------------------------------------------------------------------------------------

struct Pki {
    cert_der: CertificateDer<'static>,
    cert_pem: String,
    key_pem: String,
    key_der: Vec<u8>,
    pin: LeafPin,
}

fn gen_pki(not_before: (i32, u8, u8), not_after: (i32, u8, u8)) -> Pki {
    let key_pair = rcgen::KeyPair::generate().expect("keypair");
    let mut params =
        rcgen::CertificateParams::new(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
            .expect("params");
    params.not_before = rcgen::date_time_ymd(not_before.0, not_before.1, not_before.2);
    params.not_after = rcgen::date_time_ymd(not_after.0, not_after.1, not_after.2);
    let cert = params.self_signed(&key_pair).expect("self-signed");
    Pki {
        pin: LeafPin::of_certificate_der(cert.der()),
        cert_der: cert.der().clone(),
        cert_pem: cert.pem(),
        key_pem: key_pair.serialize_pem(),
        key_der: key_pair.serialize_der(),
    }
}

/// A currently valid certificate.
fn valid_pki() -> Pki {
    gen_pki((2020, 1, 1), (2999, 1, 1))
}

fn flip_pin(pin: LeafPin) -> LeafPin {
    let mut hex = pin.to_hex();
    let first = if hex.starts_with('0') { "1" } else { "0" };
    hex.replace_range(0..1, first);
    hex.parse().expect("pin")
}

// ---------------------------------------------------------------------------------------------
// Servers
// ---------------------------------------------------------------------------------------------

struct Server {
    addr: SocketAddr,
    svc: Arc<MockDaemon>,
    key: String,
    base_path: &'static str,
    shutdown: CancellationToken,
    _dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

impl Server {
    fn url(&self) -> String {
        format!("https://127.0.0.1:{}{}", self.addr.port(), self.base_path)
    }
}

async fn start_server(tls: Arc<ServerConfig>) -> Server {
    start_server_at(tls, "").await
}

async fn start_server_at(tls: Arc<ServerConfig>, base_path: &'static str) -> Server {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = RemoteConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        tls: true,
        insecure: false,
        trust_proxy: false,
        trusted_proxy_cidrs: Cidr::loopback_defaults(),
        remote_admin: true,
        public_origin: None,
        cookie_login: false,
        dest_root: dir.path().to_path_buf(),
        base_path: (!base_path.is_empty()).then(|| base_path.to_owned()),
        cookie_name: dm_ipc::remote::sessions::COOKIE_NAME.to_owned(),
    };
    let state = RemoteState::new(cfg.clone()).expect("state");
    let listener = RemoteListener::bind(cfg.listen, Some(tls), Vec::<Cidr>::new())
        .await
        .expect("bind");
    let addr = listener.bound_addr();
    let svc = MockDaemon::new();

    let generated = generate_key().expect("generate");
    let parsed = parse_key(&generated.full).expect("shape");
    let secret = parsed.secret.to_owned();
    let phc = tokio::task::spawn_blocking(move || hash_secret(&secret).expect("hash"))
        .await
        .expect("join");
    svc.keys.lock().unwrap().insert(
        generated.id8.clone(),
        RemoteKeyRecord {
            id8: generated.id8.clone(),
            label: "test".to_owned(),
            scope: RemoteScope::Control,
            phc,
            created_at: 1,
            last_used_at: None,
            revoked_at: None,
        },
    );

    let shutdown = CancellationToken::new();
    let service: Arc<dyn DaemonService> = svc.clone();
    tokio::spawn(serve_remote(listener, service, state, shutdown.clone()));
    Server {
        addr,
        svc,
        key: generated.full,
        base_path,
        shutdown,
        _dir: dir,
    }
}

async fn honest_server(pki: &Pki) -> Server {
    let cfg = load_server_config(pki.cert_pem.as_bytes(), pki.key_pem.as_bytes()).expect("config");
    start_server(cfg).await
}

/// Serves `cert` but signs the handshake with an UNRELATED key: the attacker holds the public
/// certificate (and therefore knows the pin) but not the private key.
#[derive(Debug)]
struct ForgedKeyResolver(Arc<CertifiedKey>);

impl ResolvesServerCert for ForgedKeyResolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

async fn impersonator_server(
    victim_cert: &CertificateDer<'static>,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Server {
    let attacker_key = rcgen::KeyPair::generate().expect("attacker key");
    let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(attacker_key.serialize_der()));
    let signing = aws_lc_rs::sign::any_supported_type(&der).expect("signing key");
    let certified = Arc::new(CertifiedKey::new(vec![victim_cert.clone()], signing));
    let mut cfg = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(versions)
        .expect("versions")
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(ForgedKeyResolver(certified)));
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    start_server(Arc::new(cfg)).await
}

fn client(server: &Server, policy: TlsPolicy) -> IpcClient {
    IpcClient::connect_remote(&server.url(), Redacted::new(server.key.clone()), policy)
        .expect("connect_remote")
}

fn text(e: &IpcError) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------------------------
// 2.1 / 2.2: matching pin works over HTTPS and WSS
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn matching_pin_serves_typed_https_methods_and_a_live_wss_event_stream() {
    let pki = valid_pki();
    check_https_and_wss(&pki, honest_server(&pki).await).await;
}

/// Task 4.1: requests and the event stream carry the base path of the `--remote` URL.
#[tokio::test]
async fn a_base_path_in_the_url_reaches_every_request_and_the_event_stream() {
    let pki = valid_pki();
    let tls = load_server_config(pki.cert_pem.as_bytes(), pki.key_pem.as_bytes()).expect("config");
    let server = start_server_at(tls, "/apps/downdeck").await;
    let bare = format!("https://127.0.0.1:{}", server.addr.port());
    let policy = TlsPolicy::PinnedLeaf(pki.pin);
    let outside = IpcClient::connect_remote(&bare, Redacted::new(server.key.clone()), policy)
        .expect("connect_remote");
    let refused = outside.health().await.expect_err("no prefix");
    assert!(
        matches!(refused, IpcError::Api { status: 404, .. }),
        "{refused:?}"
    );
    check_https_and_wss(&pki, server).await;
}

async fn check_https_and_wss(pki: &Pki, server: Server) {
    let c = client(&server, TlsPolicy::PinnedLeaf(pki.pin));

    let health = c.health().await.expect("health over HTTPS");
    assert_eq!(health.daemon_version, "0.1.0-test");
    assert!(
        c.list_downloads(&ListFilter::default(), None, None)
            .await
            .is_ok()
    );
    let queued = c
        .enqueue(&EnqueueRequest {
            url: "https://example.com/a.bin".to_owned(),
            referrer_url: None,
            source_title: None,
            headers: std::collections::BTreeMap::new(),
            dest_dir: None,
            filename: None,
            priority_mode: dm_protocol::v1::PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: None,
            max_bps: None,
            allow_private_network: false,
            start_paused: false,
            tags: Vec::new(),
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("enqueue over HTTPS");
    assert_eq!(queued.id, "mock-id");
    // Typed errors survive the remote transport.
    let missing = c.get_download("nope").await.expect_err("missing id");
    assert!(
        matches!(missing, IpcError::Api { status: 404, .. }),
        "{missing:?}"
    );

    // WSS `/v1/events` over the very same verified TLS configuration.
    let mut stream = c.subscribe_events(Some(50)).await.expect("WSS handshake");
    let tx = server.svc.tx.clone();
    let sender = tokio::spawn(async move {
        for _ in 0..200 {
            let _ = tx.send(DownloadEvent::StateChanged {
                id: "wss-probe".to_owned(),
                from: DownloadState::Queued,
                to: DownloadState::Paused,
                ts_ms: 1,
            });
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    });
    let evt = tokio::time::timeout(Duration::from_secs(10), stream.next_event())
        .await
        .expect("event within 10s")
        .expect("event ok")
        .expect("stream open");
    sender.abort();
    assert!(
        matches!(evt, DownloadEvent::StateChanged { ref id, .. } if id == "wss-probe"),
        "{evt:?}"
    );
}

#[tokio::test]
async fn wrong_api_key_is_a_typed_unauthorized_not_a_tls_failure() {
    let pki = valid_pki();
    let server = honest_server(&pki).await;
    let wrong = IpcClient::connect_remote(
        &server.url(),
        Redacted::new("ddk_aaaaaaaa_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned()),
        TlsPolicy::PinnedLeaf(pki.pin),
    )
    .expect("shape is valid");
    let err = wrong.health().await.expect_err("401");
    assert!(matches!(err, IpcError::Unauthorized(_)), "{err:?}");
    assert!(
        !text(&err).contains("bbbbbbbb"),
        "the key must never be echoed: {err}"
    );
}

// ---------------------------------------------------------------------------------------------
// 2.2: wrong pin, forged signature, expired / not-yet-valid
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn wrong_pin_fails_the_tls_handshake_before_any_http_request() {
    let pki = valid_pki();
    let server = honest_server(&pki).await;
    let c = client(&server, TlsPolicy::PinnedLeaf(flip_pin(pki.pin)));
    let err = c.health().await.expect_err("pin mismatch");
    let msg = text(&err);
    assert!(msg.contains("TLS handshake"), "{msg}");
    assert!(
        msg.contains("does not match the pinned fingerprint"),
        "{msg}"
    );
    // The WSS path uses the same configuration and fails identically.
    let Err(ws_err) = c.subscribe_events(None).await else {
        panic!("WSS must also fail on a wrong pin");
    };
    assert!(text(&ws_err).contains("pinned fingerprint"), "{ws_err}");
}

#[tokio::test]
async fn valid_pin_with_a_forged_handshake_signature_is_rejected_on_tls13_and_tls12() {
    let pki = valid_pki();
    for (label, versions) in [
        ("TLS 1.3", vec![&rustls::version::TLS13]),
        ("TLS 1.2", vec![&rustls::version::TLS12]),
    ] {
        // The impersonator presents the genuine pinned certificate (pin + validity pass) but signs
        // with another key: only a verifier that really checks the signature can catch it.
        let server = impersonator_server(&pki.cert_der, &versions).await;
        let c = client(&server, TlsPolicy::PinnedLeaf(pki.pin));
        let err = c
            .health()
            .await
            .expect_err("forged signature must not complete the handshake");
        let msg = text(&err);
        assert!(msg.contains("TLS handshake"), "{label}: {msg}");
        assert!(
            !msg.contains("does not match the pinned fingerprint"),
            "{label}: the pin DID match; the signature must be what failed: {msg}"
        );
    }
}

/// Records the real handshake signature inputs so they can be replayed directly.
#[derive(Debug)]
struct Recorder {
    inner: PinnedLeafCertVerifier,
    tls13: Mutex<Option<(Vec<u8>, DigitallySignedStruct)>>,
    tls12: Mutex<Option<(Vec<u8>, DigitallySignedStruct)>>,
}

impl ServerCertVerifier for Recorder {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, Error> {
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, Error> {
        *self.tls12.lock().unwrap() = Some((message.to_vec(), dss.clone()));
        self.inner.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, Error> {
        *self.tls13.lock().unwrap() = Some((message.to_vec(), dss.clone()));
        self.inner.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

async fn record_handshake(
    pki: &Pki,
    version: &'static rustls::SupportedProtocolVersion,
) -> Arc<Recorder> {
    let server_cfg = {
        let mut cfg = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[version])
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![pki.cert_der.clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.key_der.clone())),
            )
            .expect("cert");
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(cfg)
    };
    let server = start_server(server_cfg).await;
    let recorder = Arc::new(Recorder {
        inner: PinnedLeafCertVerifier::new(pki.pin),
        tls13: Mutex::new(None),
        tls12: Mutex::new(None),
    });
    let cfg = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(&recorder) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(server.addr)
        .await
        .expect("tcp");
    let _tls = TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .expect("honest handshake succeeds");
    recorder
}

#[tokio::test]
async fn verifier_delegates_signature_checks_and_rejects_a_corrupted_signed_message() {
    let pki = valid_pki();
    let verifier = PinnedLeafCertVerifier::new(pki.pin);

    let rec13 = record_handshake(&pki, &rustls::version::TLS13).await;
    let (msg, dss) = rec13.tls13.lock().unwrap().clone().expect("tls13 captured");
    assert!(
        verifier
            .verify_tls13_signature(&msg, &pki.cert_der, &dss)
            .is_ok(),
        "genuine TLS 1.3 handshake signature must verify"
    );
    let mut forged = msg.clone();
    let last = forged.len() - 1;
    forged[last] ^= 0x01;
    assert!(
        verifier
            .verify_tls13_signature(&forged, &pki.cert_der, &dss)
            .is_err(),
        "a flipped bit in the signed transcript must fail even though the pin matches"
    );
    // The signature is bound to the pinned certificate's key, not to just any certificate.
    let other = valid_pki();
    assert!(
        verifier
            .verify_tls13_signature(&msg, &other.cert_der, &dss)
            .is_err(),
        "signature must not verify under a different certificate's key"
    );

    let rec12 = record_handshake(&pki, &rustls::version::TLS12).await;
    let (msg, dss) = rec12.tls12.lock().unwrap().clone().expect("tls12 captured");
    assert!(
        verifier
            .verify_tls12_signature(&msg, &pki.cert_der, &dss)
            .is_ok(),
        "genuine TLS 1.2 handshake signature must verify"
    );
    let mut forged = msg.clone();
    forged[0] ^= 0x80;
    assert!(
        verifier
            .verify_tls12_signature(&forged, &pki.cert_der, &dss)
            .is_err(),
        "a flipped bit in the signed TLS 1.2 params must fail"
    );
    assert!(
        verifier
            .verify_tls12_signature(&msg, &other.cert_der, &dss)
            .is_err()
    );

    // Only the provider's schemes are advertised.
    assert_eq!(
        verifier.supported_verify_schemes(),
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    );
}

fn verify_at(
    verifier: &PinnedLeafCertVerifier,
    cert: &CertificateDer<'static>,
    secs: u64,
) -> Result<(), Error> {
    verifier
        .verify_server_cert(
            cert,
            &[],
            &ServerName::try_from("localhost").unwrap(),
            &[],
            UnixTime::since_unix_epoch(Duration::from_secs(secs)),
        )
        .map(|_| ())
}

#[test]
fn validity_window_is_enforced_inclusively_even_when_the_pin_matches() {
    let pki = gen_pki((2020, 1, 1), (2030, 1, 1));
    let window = parse_validity(pki.cert_der.as_ref()).expect("validity");
    let v = PinnedLeafCertVerifier::new(pki.pin);
    let (nb, na) = (
        u64::try_from(window.not_before).unwrap(),
        u64::try_from(window.not_after).unwrap(),
    );
    assert_eq!(nb, 1_577_836_800, "2020-01-01T00:00:00Z");
    assert!(verify_at(&v, &pki.cert_der, nb).is_ok(), "== not_before");
    assert!(verify_at(&v, &pki.cert_der, u64::midpoint(nb, na)).is_ok());
    assert!(verify_at(&v, &pki.cert_der, na).is_ok(), "== not_after");
    assert!(matches!(
        verify_at(&v, &pki.cert_der, na + 1),
        Err(Error::InvalidCertificate(
            CertificateError::ExpiredContext { .. }
        ))
    ));
    assert!(matches!(
        verify_at(&v, &pki.cert_der, nb - 1),
        Err(Error::InvalidCertificate(
            CertificateError::NotValidYetContext { .. }
        ))
    ));

    // GeneralizedTime (years >= 2050) parses the same way.
    let far = gen_pki((2020, 1, 1), (2099, 12, 31));
    let w = parse_validity(far.cert_der.as_ref()).expect("generalized time");
    assert_eq!(w.not_after, 4_102_358_400, "2099-12-31T00:00:00Z");
}

#[tokio::test]
async fn expired_and_not_yet_valid_pinned_certificates_fail_a_live_handshake() {
    for (label, pki) in [
        ("expired", gen_pki((2000, 1, 1), (2001, 1, 1))),
        ("not yet valid", gen_pki((2998, 1, 1), (2999, 1, 1))),
    ] {
        let server = honest_server(&pki).await;
        // The pin is CORRECT; the certificate is simply outside its validity period.
        let c = client(&server, TlsPolicy::PinnedLeaf(pki.pin));
        let err = c.health().await.expect_err(label);
        let msg = text(&err);
        assert!(msg.contains("TLS handshake"), "{label}: {msg}");
        let want = if label == "expired" {
            "expired"
        } else {
            "not valid"
        };
        assert!(
            msg.to_ascii_lowercase().contains(want),
            "{label}: expected `{want}` in: {msg}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// 2.1: platform verifier (S6.5 evidence) and pre-connection refusals
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn platform_verifier_rejects_a_self_signed_server_with_an_actionable_error() {
    let pki = valid_pki();
    let server = honest_server(&pki).await;
    let c = client(&server, TlsPolicy::PlatformVerifier);
    let err = c.health().await.expect_err("self-signed is not trusted");
    let msg = text(&err);
    eprintln!("S6.5 platform-verifier rejection message: {msg}");
    assert!(msg.contains("TLS handshake"), "{msg}");
    // The same certificate is accepted once pinned (the UX the S6.5 spike documents).
    let pinned = client(&server, TlsPolicy::PinnedLeaf(pki.pin));
    assert!(pinned.health().await.is_ok());
}

#[tokio::test]
async fn invalid_remote_arguments_are_refused_before_any_socket_is_opened() {
    // A plain listener that must never see a connection.
    let probe = StdListener::bind("127.0.0.1:0").expect("probe");
    probe.set_nonblocking(true).expect("nonblocking");
    let port = probe.local_addr().unwrap().port();
    let token = || Redacted::new("ddk_abcd1234_0123456789".to_owned());

    for bad in [
        format!("http://127.0.0.1:{port}"),
        format!("https://user:pass@127.0.0.1:{port}"),
        format!("https://127.0.0.1:{port}/v1/health"),
        format!("https://127.0.0.1:{port}?token=x"),
        format!("https://127.0.0.1:{port}/#frag"),
        format!("https://127.0.0.1:{port}\r\nHost: evil"),
    ] {
        let err =
            IpcClient::connect_remote(&bad, token(), TlsPolicy::PlatformVerifier).expect_err(&bad);
        assert!(text(&err).contains("invalid remote URL"), "{bad}: {err}");
    }
    for bad_token in ["", "has space", "line\nbreak", &"a".repeat(257)] {
        let err = IpcClient::connect_remote(
            &format!("https://127.0.0.1:{port}"),
            Redacted::new(bad_token.to_owned()),
            TlsPolicy::PlatformVerifier,
        )
        .expect_err("bad token");
        let msg = text(&err);
        assert!(bad_token.is_empty() || !msg.contains(bad_token), "{msg}");
    }
    assert!(
        matches!(
            probe.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ),
        "no connection may have been attempted"
    );

    // The Debug output of a built client never contains the key.
    let c = IpcClient::connect_remote(
        &format!("https://127.0.0.1:{port}"),
        Redacted::new("ddk_SECRETSENTINEL_xyz".to_owned()),
        TlsPolicy::PlatformVerifier,
    )
    .expect("client");
    assert!(!format!("{c:?}").contains("SECRETSENTINEL"));
    assert!(c.endpoint().is_none());
}

/// M6.3 Part A.2: a server that completes the TLS handshake and then goes silent must fail the RPC
/// after 30 s instead of hanging the CLI forever.
#[tokio::test]
async fn remote_rpc_that_stalls_after_the_handshake_times_out_after_30_seconds() {
    let pki = valid_pki();
    let cfg = load_server_config(pki.cert_pem.as_bytes(), pki.key_pem.as_bytes()).expect("config");
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    let acceptor = tokio_rustls::TlsAcceptor::from(cfg);
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((sock, _)) = tcp.accept().await {
            if let Ok(tls) = acceptor.accept(sock).await {
                held.push(tls); // never read, never answer
            }
        }
    });
    let c = IpcClient::connect_remote(
        &format!("https://127.0.0.1:{port}"),
        Redacted::new("ddk_abcd1234_0123456789".to_owned()),
        TlsPolicy::PinnedLeaf(pki.pin),
    )
    .expect("client");
    let started = std::time::Instant::now();
    let err = c.health().await.expect_err("stalled server must time out");
    let took = started.elapsed();
    assert!(text(&err).contains("did not answer within 30s"), "{err}");
    assert!(
        took >= Duration::from_secs(29) && took < Duration::from_secs(45),
        "took {took:?}"
    );
}
