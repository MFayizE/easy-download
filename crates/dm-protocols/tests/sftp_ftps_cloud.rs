use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_protocol::Redacted;
use dm_protocols::cloud::CloudError;
use dm_protocols::cloud::github::{resolve_git_lfs_object, resolve_github_release_asset};
use dm_protocols::cloud::hf::resolve_hf_uri;
use dm_protocols::cloud::s3::{
    EMPTY_PAYLOAD_SHA256, SigV4Credentials, SigV4Request, canonicalize_query,
    fetch_s3_object_bounded, sign_aws_sigv4,
};
use dm_protocols::ftps::{FtpsDownloadConfig, FtpsError, download_ftps, reject_ftp_crlf};
use dm_protocols::sftp::{
    HostKeyCheck, KnownHostsMode, KnownHostsStore, SftpAuth, SftpClient, SftpDownloadConfig,
    SftpError, format_sha256_fingerprint, verify_host_key,
};
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{Auth, ChannelOpenHandle, Config as SshServerConfig, Handler, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    Attrs, Data, FileAttributes, Handle, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode as SftpStatus,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[test]
fn aws_sigv4_matches_official_reference_test_vector() {
    // Official AWS Signature Version 4 Test Suite: `get-vanilla`
    // https://docs.aws.amazon.com/IAM/latest/UserGuide/create-signed-request.html
    let creds = SigV4Credentials {
        access_key_id: Redacted::new("AKIDEXAMPLE".to_owned()),
        secret_access_key: Redacted::new("wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_owned()),
        session_token: None,
        region: "us-east-1".to_owned(),
        service: "service".to_owned(),
    };
    let mut headers = BTreeMap::new();
    headers.insert("Host".to_owned(), "example.amazonaws.com".to_owned());
    headers.insert("X-Amz-Date".to_owned(), "20150830T123600Z".to_owned());

    let sig = sign_aws_sigv4(
        &SigV4Request {
            method: "GET",
            canonical_uri: "/",
            canonical_query: "Param1=value1&Param2=value2",
            headers: &headers,
            payload_sha256: EMPTY_PAYLOAD_SHA256,
            amz_date: "20150830T123600Z",
        },
        &creds,
    );

    assert_eq!(
        sig.credential_scope,
        "20150830/us-east-1/service/aws4_request"
    );
    assert_eq!(sig.signed_headers, "host;x-amz-date");
    assert_eq!(
        sig.signature_hex,
        "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"
    );
    assert_eq!(
        sig.authorization_header,
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"
    );

    // Official AWS SigV4 `get-vanilla-query-order-key-case`: unsorted query must sort to same canonical string.
    let unsorted_url =
        url::Url::parse("https://example.amazonaws.com/?Param2=value2&Param1=value1").expect("url");
    let cq = canonicalize_query(&unsorted_url);
    assert_eq!(cq, "Param1=value1&Param2=value2");
    let sig2 = sign_aws_sigv4(
        &SigV4Request {
            method: "GET",
            canonical_uri: unsorted_url.path(),
            canonical_query: &cq,
            headers: &headers,
            payload_sha256: EMPTY_PAYLOAD_SHA256,
            amz_date: "20150830T123600Z",
        },
        &creds,
    );
    assert_eq!(
        sig2.signature_hex,
        "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"
    );

    // Mixed-case, duplicate keys, RFC 3986 space encoding (`%20`, never `+`), and literal `+` -> `%2B`!
    let tricky = url::Url::parse("https://example.amazonaws.com/?foo=Zoo&Bar=1&foo=aha&a%20b=c+d")
        .expect("tricky url");
    assert_eq!(
        canonicalize_query(&tricky),
        "Bar=1&a%20b=c%2Bd&foo=Zoo&foo=aha"
    );
    let plus_url =
        url::Url::parse("https://example.amazonaws.com/?prefix=a+b&k=1%202").expect("plus url");
    assert_eq!(canonicalize_query(&plus_url), "k=1%202&prefix=a%2Bb");
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn s3_blocks_loopback_ssrf_and_strips_auth_and_security_token_on_cross_origin_302() {
    let cdn_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind cdn");
    let cdn_addr = cdn_listener.local_addr().expect("cdn addr");
    let cdn_leaked = Arc::new(AtomicUsize::new(0));
    let cdn_leaked_s = Arc::clone(&cdn_leaked);
    let _cdn_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = cdn_listener.accept().await else {
                break;
            };
            let leaked = Arc::clone(&cdn_leaked_s);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    if req.headers().contains_key(http::header::AUTHORIZATION)
                        || req.headers().contains_key("x-amz-security-token")
                    {
                        leaked.fetch_add(1, Ordering::SeqCst);
                    }
                    async move {
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .body(Full::new(Bytes::from_static(b"s3-payload")))
                                .expect("resp"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    let s3_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind s3");
    let s3_addr = s3_listener.local_addr().expect("s3 addr");
    let s3_hits = Arc::new(AtomicUsize::new(0));
    let s3_hits_s = Arc::clone(&s3_hits);
    let redirect_target = format!("http://{cdn_addr}/object.bin");
    let _s3_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = s3_listener.accept().await else {
                break;
            };
            let hits = Arc::clone(&s3_hits_s);
            let target = redirect_target.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    hits.fetch_add(1, Ordering::SeqCst);
                    assert!(req.headers().contains_key(http::header::AUTHORIZATION));
                    assert!(req.headers().contains_key("x-amz-security-token"));
                    let loc = target.clone();
                    async move {
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::FOUND)
                                .header(http::header::LOCATION, loc)
                                .body(Full::new(Bytes::new()))
                                .expect("302"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    let creds = SigV4Credentials {
        access_key_id: Redacted::new("AKIAFAKE".to_owned()),
        secret_access_key: Redacted::new("SECRETFAKE".to_owned()),
        session_token: Some(Redacted::new("TEMP_TOKEN_XYZ".to_owned())),
        region: "us-east-1".to_owned(),
        service: "s3".to_owned(),
    };
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let ep = format!("http://{s3_addr}");

    // 1. Default allow_private_network = false MUST block loopback with 0 hits.
    let err = fetch_s3_object_bounded(
        &transport,
        "s3://my-bucket/object.bin",
        Some(&ep),
        &creds,
        "20261220T120000Z",
        false,
        None,
        1024,
        CancellationToken::new(),
    )
    .await
    .expect_err("loopback S3 must be blocked");
    assert!(matches!(err, CloudError::SsrfBlocked(_)));
    assert_eq!(s3_hits.load(Ordering::SeqCst), 0);

    // 2. With allow_private_network = true, cross-origin 302 MUST strip auth & session token.
    let data = fetch_s3_object_bounded(
        &transport,
        "s3://my-bucket/object.bin",
        Some(&ep),
        &creds,
        "20261220T120000Z",
        true,
        None,
        1024,
        CancellationToken::new(),
    )
    .await
    .expect("s3 fetch via 302");
    assert_eq!(data, b"s3-payload");
    assert_eq!(cdn_leaked.load(Ordering::SeqCst), 0);
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn huggingface_and_github_releases_and_lfs_resolve_without_leaking_tokens() {
    let expected_sha = "a".repeat(64);
    let hf_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hf");
    let hf_addr = hf_listener.local_addr().expect("hf addr");
    let hf_auth_seen = Arc::new(AtomicUsize::new(0));
    let hf_auth_s = Arc::clone(&hf_auth_seen);
    let sha_hf = expected_sha.clone();
    let _hf_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = hf_listener.accept().await else {
                break;
            };
            let auth_seen = Arc::clone(&hf_auth_s);
            let sha = sha_hf.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let has_tok = req
                        .headers()
                        .get(http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        == Some("Bearer hf_secret_token");
                    if has_tok {
                        auth_seen.fetch_add(1, Ordering::SeqCst);
                    }
                    let sha = sha.clone();
                    async move {
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::FOUND)
                                .header(http::header::LOCATION, "https://cdn-lfs.example.org/blob")
                                .header("X-Linked-Etag", format!("\"{sha}\""))
                                .header("X-Xet-Hash", "xet-abc123")
                                .header("X-Linked-Size", "42000")
                                .body(Full::new(Bytes::new()))
                                .expect("302"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let hf_res = resolve_hf_uri(
        &transport,
        "hf://org/model/weights.safetensors@v1.0",
        Some(&format!("http://{hf_addr}")),
        Some(&Redacted::new("hf_secret_token".to_owned())),
        true,
        None,
        CancellationToken::new(),
    )
    .await
    .expect("hf resolve");
    assert_eq!(hf_auth_seen.load(Ordering::SeqCst), 1);
    assert!(
        hf_res.headers.is_empty(),
        "hf_token must NEVER be forwarded to CDN"
    );
    assert_eq!(
        hf_res.expected_sha256.as_deref(),
        Some(expected_sha.as_str())
    );
    assert_eq!(hf_res.xet_hash.as_deref(), Some("xet-abc123"));
    assert_eq!(hf_res.expected_size, Some(42_000));

    // GitHub Releases + Git LFS mock server
    let gh_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind gh");
    let gh_addr = gh_listener.local_addr().expect("gh addr");
    let sha_gh = expected_sha.clone();
    let _gh_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = gh_listener.accept().await else {
                break;
            };
            let sha = sha_gh.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let path = req.uri().path().to_owned();
                    let sha = sha.clone();
                    async move {
                        if path.ends_with("/releases/tags/v2.0") {
                            let body = format!(
                                r#"{{"assets":[{{"name":"app.tar.gz","size":999,"browser_download_url":"https://objects.githubusercontent.com/app.tar.gz","digest":"sha256:{sha}"}}]}}"#
                            );
                            Ok::<_, Infallible>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .body(Full::new(Bytes::from(body)))
                                    .expect("gh"),
                            )
                        } else if path.ends_with("/info/lfs/objects/batch") {
                            let _ = req.into_body().collect().await;
                            let body = format!(
                                r#"{{"transfer":"basic","objects":[{{"oid":"{sha}","size":1234,"actions":{{"download":{{"href":"https://lfs-cdn.example.org/obj","header":{{"X-Lfs-Sig":"abc"}}}}}}}}]}}"#
                            );
                            Ok(Response::builder()
                                .status(StatusCode::OK)
                                .body(Full::new(Bytes::from(body)))
                                .expect("lfs"))
                        } else {
                            Ok(Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(Full::new(Bytes::new()))
                                .expect("404"))
                        }
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    let gh_base = format!("http://{gh_addr}");
    let gh_res = resolve_github_release_asset(
        &transport,
        "gh://acme/tool@v2.0/app.tar.gz",
        Some(&gh_base),
        Some(&Redacted::new("ghp_secret".to_owned())),
        true,
        None,
        CancellationToken::new(),
    )
    .await
    .expect("gh resolve");
    assert!(
        gh_res.headers.is_empty(),
        "github_token must NOT attach to asset URL"
    );
    assert_eq!(
        gh_res.expected_sha256.as_deref(),
        Some(expected_sha.as_str())
    );
    assert_eq!(gh_res.expected_size, Some(999));

    let lfs_res = resolve_git_lfs_object(
        &transport,
        &format!("{gh_base}/acme/repo"),
        &expected_sha,
        1234,
        Some(&Redacted::new("ghp_secret".to_owned())),
        true,
        None,
        CancellationToken::new(),
    )
    .await
    .expect("lfs resolve");
    assert_eq!(
        lfs_res.expected_sha256.as_deref(),
        Some(expected_sha.as_str())
    );
    assert!(lfs_res.headers.contains_key("X-Lfs-Sig"));
}

struct MockSftpFs {
    payload: Arc<Vec<u8>>,
}

#[allow(clippy::unused_async_trait_impl)]
impl russh_sftp::server::Handler for MockSftpFs {
    type Error = SftpStatus;

    fn unimplemented(&self) -> Self::Error {
        SftpStatus::OpUnsupported
    }

    async fn open(
        &mut self,
        id: u32,
        _filename: SftpString,
        _pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        Ok(Handle {
            id,
            handle: SftpHandle::from("h0".to_owned()),
        })
    }

    async fn stat(&mut self, id: u32, _path: SftpString) -> Result<Attrs, Self::Error> {
        Ok(Attrs {
            id,
            attrs: FileAttributes {
                size: Some(self.payload.len() as u64),
                ..FileAttributes::default()
            },
        })
    }

    async fn read(
        &mut self,
        id: u32,
        _handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let start = usize::try_from(offset).unwrap_or(self.payload.len());
        if start >= self.payload.len() {
            return Err(SftpStatus::Eof);
        }
        let end = start.saturating_add(len as usize).min(self.payload.len());
        Ok(Data {
            id,
            data: self.payload[start..end].to_vec(),
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(Status {
            id,
            status_code: SftpStatus::Ok,
            error_message: String::new(),
            language_tag: "en".to_owned(),
        })
    }
}

struct MockSshHandler {
    payload: Arc<Vec<u8>>,
    auth_attempts: Arc<AtomicUsize>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

#[allow(clippy::unused_async_trait_impl)]
impl Handler for MockSshHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.auth_attempts.fetch_add(1, Ordering::SeqCst);
        if user == "tester" && password == "s3cret" {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cid = channel.id();
        self.channels.insert(cid, channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp"
            && let Some(channel) = self.channels.remove(&channel_id)
        {
            let _ = session.channel_success(channel_id);
            let sftp = MockSftpFs {
                payload: Arc::clone(&self.payload),
            };
            tokio::spawn(async move {
                russh_sftp::server::run(channel.into_stream(), sftp).await;
            });
        } else {
            let _ = session.channel_failure(channel_id);
        }
        Ok(())
    }
}

async fn spawn_mock_sftp_server(
    key: PrivateKey,
    payload: Vec<u8>,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ssh");
    let addr = listener.local_addr().expect("ssh addr");
    let auth_attempts = Arc::new(AtomicUsize::new(0));
    let auth_s = Arc::clone(&auth_attempts);
    let data = Arc::new(payload);
    let cfg = Arc::new(SshServerConfig {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        ..SshServerConfig::default()
    });

    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let cfg_c = Arc::clone(&cfg);
            let handler = MockSshHandler {
                payload: Arc::clone(&data),
                auth_attempts: Arc::clone(&auth_s),
                channels: HashMap::new(),
            };
            tokio::spawn(async move {
                let _ = russh::server::run_stream(cfg_c, stream, handler).await;
            });
        }
    });
    (addr, auth_attempts, task)
}

fn make_test_ed25519_key(seed: u8) -> PrivateKey {
    let kp = Ed25519Keypair::from_seed(&[seed; 32]);
    PrivateKey::from(kp)
}

#[tokio::test]
async fn sftp_enforces_tofu_rejects_mitm_and_isolates_portable_known_hosts() {
    let key1 = make_test_ed25519_key(1);
    let key2 = make_test_ed25519_key(2);
    let expected_fp1 = format_sha256_fingerprint(key1.public_key());
    let payload = b"hello-from-pure-rust-sftp-server".to_vec();

    let (addr1, auth1, _t1) = spawn_mock_sftp_server(key1.clone(), payload.clone()).await;
    let url1 = format!("sftp://tester@127.0.0.1:{}/pub/hello.txt", addr1.port());

    let dir = TempDir::new().expect("tempdir");
    let portable_kh = dir.path().join("portable").join("known_hosts");
    let dl_dir = dir.path().join("downloads");
    let store = KnownHostsStore::new(KnownHostsMode::Portable {
        app_known_hosts: portable_kh.clone(),
    });
    assert!(
        store.mode().system_known_hosts_path().is_none(),
        "Portable Mode MUST NEVER access host ~/.ssh/known_hosts"
    );

    let client = SftpClient::new(store.clone());
    let cfg = SftpDownloadConfig {
        auth: SftpAuth::Password {
            username: "tester".to_owned(),
            password: Redacted::new("s3cret".to_owned()),
        },
        allow_private_network: true,
        resume: false,
        overwrite_existing: false,
        connect_timeout: Duration::from_secs(5),
        origin_timestamp_secs: 1_700_000_000,
        network_binding: dm_platform::NetworkBindingPolicy::default(),
        proxy: None,
        hooks: dm_protocols::hooks::Hooks::default(),
    };

    // 1. Unknown host MUST fail closed BEFORE transmitting credentials!
    let err = client
        .download(&url1, &dl_dir, cfg.clone(), CancellationToken::new())
        .await
        .expect_err("unknown host must fail closed");
    let key_openssh = match err {
        SftpError::UnknownHostKey {
            sha256_fingerprint,
            key_openssh,
            ..
        } => {
            assert_eq!(sha256_fingerprint, expected_fp1);
            key_openssh
        }
        other => panic!("expected UnknownHostKey, got {other:?}"),
    };
    assert_eq!(
        auth1.load(Ordering::SeqCst),
        0,
        "credentials MUST NOT be sent before host key approval"
    );

    // 2. Explicit TOFU approval writes app-owned known_hosts (0600 on Unix) & allows download.
    store
        .approve_host_key("127.0.0.1", addr1.port(), &key_openssh)
        .expect("approve");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&portable_kh)
            .expect("meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    let report = client
        .download(&url1, &dl_dir, cfg.clone(), CancellationToken::new())
        .await
        .expect("sftp download after TOFU");
    assert_eq!(report.host_key_fingerprint, expected_fp1);
    assert_eq!(std::fs::read(&report.final_path).expect("read"), payload);

    // 3. Changed host key on same host:port MUST fail HARD with HostKeyMismatch & ZERO auth!
    let (addr_mitm, auth_mitm, _t2) = spawn_mock_sftp_server(key2, payload).await;
    // Pin key1 for addr_mitm's port first, then connect to server presenting key2.
    store
        .approve_host_key("127.0.0.1", addr_mitm.port(), &key_openssh)
        .expect("pin key1");
    let url_mitm = format!("sftp://tester@127.0.0.1:{}/pub/hello.txt", addr_mitm.port());
    let dl_dir_mitm = dir.path().join("downloads_mitm");
    std::fs::create_dir_all(&dl_dir_mitm).expect("dl_dir_mitm");
    let mitm_err = client
        .download(&url_mitm, &dl_dir_mitm, cfg, CancellationToken::new())
        .await
        .expect_err("changed host key must fail hard");
    assert!(
        matches!(mitm_err, SftpError::HostKeyMismatch { .. }),
        "expected HostKeyMismatch, got {mitm_err:?}"
    );
    assert_eq!(auth_mitm.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn ftps_refuses_plaintext_by_default_rejects_crlf_and_blocks_loopback_ssrf() {
    // 1. CRLF / NUL rejected unconditionally.
    for bad in ["user\r\nQUIT", "pass\nUSER evil", "file\0.bin"] {
        assert!(matches!(
            reject_ftp_crlf("test", bad),
            Err(FtpsError::UnsafeInput { .. })
        ));
    }

    // 2. Plaintext mock FTP server rejecting AUTH TLS -> client MUST fail closed without sending USER/PASS!
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ftp");
    let addr = listener.local_addr().expect("ftp addr");
    let creds_seen = Arc::new(AtomicUsize::new(0));
    let creds_s = Arc::clone(&creds_seen);
    let _ftp_task = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let _ = sock.write_all(b"220 mock-ftp ready\r\n").await;
            let mut buf = [0u8; 512];
            while let Ok(n) = sock.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let line = String::from_utf8_lossy(&buf[..n]);
                if line.contains("USER") || line.contains("PASS") {
                    creds_s.fetch_add(1, Ordering::SeqCst);
                }
                if line.starts_with("AUTH") {
                    let _ = sock.write_all(b"500 AUTH TLS not supported\r\n").await;
                }
            }
        }
    });

    let dir = TempDir::new().expect("tempdir");
    let url = format!("ftp://127.0.0.1:{}/pub/file.bin", addr.port());

    // Loopback SSRF check first
    let ssrf_err = download_ftps(
        &url,
        dir.path(),
        FtpsDownloadConfig::default(),
        CancellationToken::new(),
    )
    .await
    .expect_err("loopback FTP blocked by SSRF");
    assert!(matches!(ssrf_err, FtpsError::SsrfBlocked(_)));

    // With allow_private_network = true but allow_plaintext_ftp = false -> TlsRequired!
    let tls_err = download_ftps(
        &url,
        dir.path(),
        FtpsDownloadConfig {
            allow_private_network: true,
            allow_plaintext_ftp: false,
            username: "tester".to_owned(),
            password: Redacted::new("secret_ftp_pw".to_owned()),
            ..FtpsDownloadConfig::default()
        },
        CancellationToken::new(),
    )
    .await
    .expect_err("plaintext FTP must fail closed");
    assert!(matches!(tls_err, FtpsError::TlsRequired(_)));
    assert_eq!(
        creds_seen.load(Ordering::SeqCst),
        0,
        "FTP credentials MUST NOT be sent over plaintext when allow_plaintext_ftp=false"
    );
}

fn encode_base64_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[test]
fn known_hosts_supports_multi_key_and_hashed_entries_and_detects_mitm() {
    let key1 = make_test_ed25519_key(11);
    let key2 = make_test_ed25519_key(22);
    let key3 = make_test_ed25519_key(33);
    let dir = TempDir::new().expect("tempdir");
    let app_kh = dir.path().join("app_known_hosts");
    let sys_kh = dir.path().join("sys_known_hosts");

    // 1. Multi-key plain host entry (key1 + key2 in system known_hosts): BOTH trusted, key3 Mismatch!
    let k1_ssh = key1.public_key().to_openssh().expect("k1");
    let k2_ssh = key2.public_key().to_openssh().expect("k2");
    std::fs::write(
        &sys_kh,
        format!("example.org {k1_ssh}\nexample.org {k2_ssh}\n"),
    )
    .expect("write sys_kh");
    assert!(matches!(
        verify_host_key("example.org", 22, key1.public_key(), &app_kh, Some(&sys_kh)),
        HostKeyCheck::Trusted { .. }
    ));
    assert!(matches!(
        verify_host_key("example.org", 22, key2.public_key(), &app_kh, Some(&sys_kh)),
        HostKeyCheck::Trusted { .. }
    ));
    assert!(matches!(
        verify_host_key("example.org", 22, key3.public_key(), &app_kh, Some(&sys_kh)),
        HostKeyCheck::Mismatch { .. }
    ));

    // 2. OpenSSH |1|<salt_b64>|<hmac_sha1_b64> hashed host entry (non-default port 2222).
    let salt = b"0123456789abcdef0123";
    let hmac_key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, salt);
    let tag = aws_lc_rs::hmac::sign(&hmac_key, b"[git.internal.test]:2222");
    let hashed = format!(
        "|1|{}|{}",
        encode_base64_std(salt),
        encode_base64_std(tag.as_ref())
    );
    std::fs::write(&app_kh, format!("{hashed} {k2_ssh}\n")).expect("write app_kh");
    assert!(matches!(
        verify_host_key(
            "git.internal.test",
            2222,
            key2.public_key(),
            &app_kh,
            Some(&sys_kh)
        ),
        HostKeyCheck::Trusted { .. }
    ));
    assert!(matches!(
        verify_host_key(
            "git.internal.test",
            2222,
            key3.public_key(),
            &app_kh,
            Some(&sys_kh)
        ),
        HostKeyCheck::Mismatch { .. }
    ));
    assert!(matches!(
        verify_host_key(
            "other.host",
            2222,
            key2.public_key(),
            &app_kh,
            Some(&sys_kh)
        ),
        HostKeyCheck::Unknown { .. }
    ));
}

#[tokio::test]
async fn huggingface_resolves_relative_302_location_without_forwarding_token() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hf rel");
    let addr = listener.local_addr().expect("addr");
    let _task = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let svc = service_fn(|_req: Request<Incoming>| async move {
                Ok::<_, Infallible>(
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(
                            http::header::LOCATION,
                            "/api/resolve-cache/models/org/repo/blob.bin?etag=abc",
                        )
                        .body(Full::new(Bytes::new()))
                        .expect("302"),
                )
            });
            let _ = AutoServerBuilder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        }
    });

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let res = resolve_hf_uri(
        &transport,
        "hf://org/repo/blob.bin",
        Some(&format!("http://{addr}")),
        Some(&Redacted::new("hf_rel_secret".to_owned())),
        true,
        None,
        CancellationToken::new(),
    )
    .await
    .expect("relative 302 resolve");
    assert_eq!(
        res.download_url,
        format!("http://{addr}/api/resolve-cache/models/org/repo/blob.bin?etag=abc")
    );
    assert!(
        res.headers.is_empty(),
        "hf_token must NOT be forwarded on relative 302 either"
    );
}

#[tokio::test]
async fn huggingface_preserves_token_on_same_origin_direct_200() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hf 200");
    let addr = listener.local_addr().expect("addr");
    let _task = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let svc = service_fn(|_req: Request<Incoming>| async move {
                Ok::<_, Infallible>(
                    Response::builder()
                        .status(StatusCode::OK)
                        .body(Full::new(Bytes::from_static(b"small-private-config")))
                        .expect("200"),
                )
            });
            let _ = AutoServerBuilder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        }
    });

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let res = resolve_hf_uri(
        &transport,
        "hf://org/private-repo/config.json",
        Some(&format!("http://{addr}")),
        Some(&Redacted::new("hf_direct_secret".to_owned())),
        true,
        None,
        CancellationToken::new(),
    )
    .await
    .expect("direct 200 resolve");
    assert_eq!(
        res.headers
            .get("Authorization")
            .map(Redacted::expose_secret)
            .map(String::as_str),
        Some("Bearer hf_direct_secret")
    );
}

#[tokio::test]
async fn ftps_ignores_hostile_pasv_redirect_ip_and_honors_kill_switch() {
    // Hostile mock FTP server whose `227 PASV` points to a canary listener on a DIFFERENT port
    // (127.0.0.1:<canary>) — with `allow_plaintext_ftp = true` + `set_passive_nat_workaround(true)`
    // the client ignores the foreign IP and connects strictly to the validated control peer IP.
    let canary_listener = TcpListener::bind("127.0.0.1:0").await.expect("canary");
    let canary_port = canary_listener.local_addr().expect("canary addr").port();

    let ctrl_listener = TcpListener::bind("127.0.0.1:0").await.expect("ctrl");
    let ctrl_addr = ctrl_listener.local_addr().expect("ctrl addr");
    let _ctrl = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ctrl_listener.accept().await {
            let _ = sock.write_all(b"220 mock-ftp\r\n").await;
            let mut buf = [0u8; 512];
            while let Ok(n) = sock.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let line = String::from_utf8_lossy(&buf[..n]);
                if line.starts_with("AUTH") {
                    let _ = sock.write_all(b"500 nope\r\n").await;
                    break;
                } else if line.starts_with("USER") {
                    let _ = sock.write_all(b"331 ok\r\n").await;
                } else if line.starts_with("PASS") {
                    let _ = sock.write_all(b"230 ok\r\n").await;
                } else if line.starts_with("TYPE") {
                    let _ = sock.write_all(b"200 ok\r\n").await;
                } else if line.starts_with("SIZE") {
                    let _ = sock.write_all(b"213 4\r\n").await;
                } else if line.starts_with("PASV") {
                    // Advertise a DIFFERENT host IP (169.254.169.254 IMDS!)
                    let p1 = canary_port >> 8;
                    let p2 = canary_port & 0xff;
                    let _ = sock
                        .write_all(format!("227 (169,254,169,254,{p1},{p2})\r\n").as_bytes())
                        .await;
                } else if line.starts_with("RETR") {
                    let _ = sock.write_all(b"150 opening\r\n").await;
                    if let Ok((mut ds, _)) = canary_listener.accept().await {
                        let _ = ds.write_all(b"safe").await;
                    }
                    let _ = sock.write_all(b"226 done\r\n").await;
                } else if line.starts_with("QUIT") {
                    let _ = sock.write_all(b"221 bye\r\n").await;
                    break;
                }
            }
        }
    });

    let dir = TempDir::new().expect("tempdir");
    // 1. Kill-switch with missing NIC fails closed BEFORE any DNS/TCP!
    let ks_err = download_ftps(
        &format!("ftp://127.0.0.1:{}/pub/data.bin", ctrl_addr.port()),
        dir.path(),
        FtpsDownloadConfig {
            allow_private_network: true,
            allow_plaintext_ftp: true,
            network_binding: dm_platform::NetworkBindingPolicy {
                bind_interface: Some(dm_platform::NetworkInterface::by_name(
                    "downdeck-nonexistent-tun99",
                )),
                vpn_kill_switch: true,
            },
            ..FtpsDownloadConfig::default()
        },
        CancellationToken::new(),
    )
    .await
    .expect_err("kill-switch must fail closed");
    assert!(ks_err.to_string().contains("VPN kill-switch"));

    // 2. Hostile PASV reply `169.254.169.254` is rewritten to validated control peer `127.0.0.1`!
    let report = download_ftps(
        &format!("ftp://127.0.0.1:{}/pub/data.bin", ctrl_addr.port()),
        dir.path(),
        FtpsDownloadConfig {
            allow_private_network: true,
            allow_plaintext_ftp: true,
            ..FtpsDownloadConfig::default()
        },
        CancellationToken::new(),
    )
    .await
    .expect("PASV NAT workaround must redirect hostile 169.254.169.254 back to control peer");
    assert_eq!(std::fs::read(&report.final_path).expect("read"), b"safe");
}

// ---------------------------------------------------------------------------------------------
// Phase 6 M6.1: `.ddpart` offset resume for FTP(S) (`REST`) and SFTP (seek)
// ---------------------------------------------------------------------------------------------

/// Minimal plaintext FTP server with `SIZE` / `REST` / `RETR` support. Returns the control address
/// and the offsets requested through `REST` (one entry per RETR).
async fn spawn_rest_ftp_server(
    payload: Arc<Vec<u8>>,
) -> (SocketAddr, Arc<std::sync::Mutex<Vec<u64>>>) {
    let ctrl = TcpListener::bind("127.0.0.1:0").await.expect("ctrl");
    let addr = ctrl.local_addr().expect("ctrl addr");
    let rests = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let rests_s = Arc::clone(&rests);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = ctrl.accept().await {
            let payload = Arc::clone(&payload);
            let rests = Arc::clone(&rests_s);
            tokio::spawn(async move {
                let data_l = TcpListener::bind("127.0.0.1:0").await.expect("data");
                let data_port = data_l.local_addr().expect("data addr").port();
                let _ = sock.write_all(b"220 mock-ftp\r\n").await;
                let mut rest_off = 0u64;
                let mut buf = [0u8; 512];
                while let Ok(n) = sock.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let line = String::from_utf8_lossy(&buf[..n]).to_string();
                    let reply: String = if line.starts_with("AUTH") {
                        "500 no tls\r\n".into()
                    } else if line.starts_with("USER") {
                        "331 ok\r\n".into()
                    } else if line.starts_with("PASS") {
                        "230 ok\r\n".into()
                    } else if line.starts_with("TYPE") {
                        "200 ok\r\n".into()
                    } else if line.starts_with("SIZE") {
                        format!("213 {}\r\n", payload.len())
                    } else if let Some(off) = line.strip_prefix("REST") {
                        rest_off = off.trim().parse().unwrap_or(0);
                        "350 restarting\r\n".into()
                    } else if line.starts_with("PASV") {
                        format!(
                            "227 Entering Passive Mode (127,0,0,1,{},{})\r\n",
                            data_port >> 8,
                            data_port & 0xff
                        )
                    } else if line.starts_with("RETR") {
                        rests.lock().expect("rests").push(rest_off);
                        let _ = sock.write_all(b"150 opening\r\n").await;
                        if let Ok((mut ds, _)) = data_l.accept().await {
                            let start = usize::try_from(rest_off).unwrap_or(payload.len());
                            let _ = ds.write_all(&payload[start.min(payload.len())..]).await;
                        }
                        "226 done\r\n".into()
                    } else if line.starts_with("QUIT") {
                        let _ = sock.write_all(b"221 bye\r\n").await;
                        break;
                    } else {
                        "502 nope\r\n".into()
                    };
                    let _ = sock.write_all(reply.as_bytes()).await;
                }
            });
        }
    });
    (addr, rests)
}

#[tokio::test]
async fn ftp_resumes_from_ddpart_offset_with_rest_and_restarts_when_disabled() {
    let payload: Arc<Vec<u8>> = Arc::new((0..100_000u32).map(|i| (i % 251) as u8).collect());
    let (addr, rests) = spawn_rest_ftp_server(Arc::clone(&payload)).await;
    let url = format!("ftp://127.0.0.1:{}/pub/data.bin", addr.port());
    let cfg = |resume: bool| FtpsDownloadConfig {
        allow_private_network: true,
        allow_plaintext_ftp: true,
        resume,
        ..FtpsDownloadConfig::default()
    };

    // A paused transfer left the first 40_000 bytes in `data.bin.ddpart`.
    let dir = TempDir::new().expect("tempdir");
    std::fs::write(dir.path().join("data.bin.ddpart"), &payload[..40_000]).expect("stage");
    let report = download_ftps(&url, dir.path(), cfg(true), CancellationToken::new())
        .await
        .expect("resumed FTP download");
    assert_eq!(report.resumed_from_offset, 40_000);
    assert_eq!(std::fs::read(&report.final_path).expect("final"), *payload);
    assert_eq!(*rests.lock().expect("rests"), vec![40_000]);

    // `resume = false` (restart_from_zero) ignores the staged bytes and truncates them.
    let dir2 = TempDir::new().expect("tempdir2");
    std::fs::write(dir2.path().join("data.bin.ddpart"), b"stale-garbage").expect("stage");
    let report2 = download_ftps(&url, dir2.path(), cfg(false), CancellationToken::new())
        .await
        .expect("fresh FTP download");
    assert_eq!(report2.resumed_from_offset, 0);
    assert_eq!(
        std::fs::read(&report2.final_path).expect("final2"),
        *payload
    );
}

#[tokio::test]
async fn sftp_resumes_from_ddpart_offset_and_truncates_when_resume_disabled() {
    let key = make_test_ed25519_key(9);
    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    let (addr, _auth, _task) = spawn_mock_sftp_server(key.clone(), payload.clone()).await;
    let url = format!("sftp://tester@127.0.0.1:{}/pub/data.bin", addr.port());

    let dir = TempDir::new().expect("tempdir");
    let store = KnownHostsStore::new(KnownHostsMode::Portable {
        app_known_hosts: dir.path().join("kh"),
    });
    store
        .approve_host_key(
            "127.0.0.1",
            addr.port(),
            &key.public_key().to_openssh().expect("openssh"),
        )
        .expect("approve");
    let client = SftpClient::new(store);
    let cfg = |resume: bool| SftpDownloadConfig {
        auth: SftpAuth::Password {
            username: "tester".to_owned(),
            password: Redacted::new("s3cret".to_owned()),
        },
        allow_private_network: true,
        resume,
        overwrite_existing: false,
        connect_timeout: Duration::from_secs(5),
        origin_timestamp_secs: 1_700_000_000,
        network_binding: dm_platform::NetworkBindingPolicy::default(),
        proxy: None,
        hooks: dm_protocols::hooks::Hooks::default(),
    };

    let dl1 = dir.path().join("dl1");
    std::fs::create_dir_all(&dl1).expect("dl1");
    std::fs::write(dl1.join("data.bin.ddpart"), &payload[..70_000]).expect("stage");
    let r1 = client
        .download(&url, &dl1, cfg(true), CancellationToken::new())
        .await
        .expect("resumed sftp download");
    assert_eq!(r1.resumed_from_offset, 70_000);
    assert_eq!(std::fs::read(&r1.final_path).expect("final"), payload);

    let dl2 = dir.path().join("dl2");
    std::fs::create_dir_all(&dl2).expect("dl2");
    std::fs::write(dl2.join("data.bin.ddpart"), b"stale").expect("stage");
    let r2 = client
        .download(&url, &dl2, cfg(false), CancellationToken::new())
        .await
        .expect("fresh sftp download");
    assert_eq!(r2.resumed_from_offset, 0);
    assert_eq!(std::fs::read(&r2.final_path).expect("final2"), payload);
}
