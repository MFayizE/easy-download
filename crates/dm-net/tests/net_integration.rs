use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_core::error::NetError;
use dm_core::scheduler::BLOCK_SIZE;
use dm_core::traits::{BoxFuture, DnsResolver, HttpTransport, ProbeRequest, RangeRequest};
use dm_net::{NetworkTimeouts, SecureHttpTransport, TlsRootPolicy, TransportConfig};
use dm_protocol::Redacted;
use dm_protocol::v1::{Http3Mode, ProtocolKind, ProxyScheme, ProxySpec};
use fast_socks5::server::{AuthMethodSuccessState as _, NoAuthentication, Socks5ServerProtocol};
use fast_socks5::util::target_addr::TargetAddr;
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use quinn::crypto::rustls::QuicServerConfig;
use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::ServerConfig;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

fn make_cert(sans: &[&str]) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let CertifiedKey { cert, signing_key } =
        generate_simple_self_signed(sans.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
            .expect("generate self-signed cert");
    let cert_der = cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(signing_key.serialize_der()));
    (cert_der, key_der)
}

fn make_tls_server_config(
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    alpn: &[&[u8]],
) -> Arc<ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("tls versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .expect("server cert");
    cfg.alpn_protocols = alpn.iter().map(|p| (*p).to_vec()).collect();
    Arc::new(cfg)
}

async fn drain_stream(mut stream: Box<dyn dm_core::traits::ByteChunkStream>) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(res) = stream.next_chunk().await {
        let chunk = res.expect("stream chunk");
        out.extend_from_slice(&chunk);
    }
    out
}

fn parse_req_range(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let raw = headers.get(http::header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: usize = s.parse().ok()?;
    let end: usize = e.parse().ok()?;
    if start <= end && end < total {
        Some((start, end))
    } else {
        None
    }
}

fn build_file_response(
    method: &Method,
    req_headers: &HeaderMap,
    payload: &Bytes,
    etag: &str,
    head_returns_405: bool,
    alt_svc: Option<&str>,
    ignore_range: bool,
) -> Response<Full<Bytes>> {
    if *method == Method::HEAD && head_returns_405 {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .body(Full::new(Bytes::new()))
            .expect("405 resp");
    }

    let mut builder = Response::builder()
        .header(http::header::ETAG, etag)
        .header(http::header::ACCEPT_RANGES, "bytes")
        .header(
            http::header::CONTENT_DISPOSITION,
            r#"attachment; filename="fallback.bin"; filename*=UTF-8''release%20bundle.bin"#,
        )
        .header(http::header::CONTENT_TYPE, "application/octet-stream");

    if let Some(alt) = alt_svc {
        builder = builder.header(http::header::ALT_SVC, alt);
    }

    if !ignore_range && let Some((start, end)) = parse_req_range(req_headers, payload.len()) {
        let slice = payload.slice(start..=end);
        let body = if *method == Method::HEAD {
            Bytes::new()
        } else {
            slice.clone()
        };
        return builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(
                http::header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{}", payload.len()),
            )
            .header(http::header::CONTENT_LENGTH, slice.len().to_string())
            .body(Full::new(body))
            .expect("206 resp");
    }

    let body = if *method == Method::HEAD {
        Bytes::new()
    } else {
        payload.clone()
    };
    builder
        .status(StatusCode::OK)
        .header(http::header::CONTENT_LENGTH, payload.len().to_string())
        .body(Full::new(body))
        .expect("200 resp")
}

async fn spawn_http_server(
    payload: Bytes,
    tls: Option<Arc<ServerConfig>>,
    head_returns_405: bool,
    alt_svc: Option<String>,
    ignore_range: bool,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind tcp");
    let addr = listener.local_addr().expect("local addr");
    let acceptor = tls.map(TlsAcceptor::from);

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let payload = payload.clone();
            let acceptor = acceptor.clone();
            let alt_svc = alt_svc.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let payload = payload.clone();
                    let alt_svc = alt_svc.clone();
                    async move {
                        let resp = build_file_response(
                            req.method(),
                            req.headers(),
                            &payload,
                            "\"etag-v1\"",
                            head_returns_405,
                            alt_svc.as_deref(),
                            ignore_range,
                        );
                        Ok::<_, Infallible>(resp)
                    }
                });

                if let Some(acc) = acceptor {
                    if let Ok(tls_stream) = acc.accept(tcp).await {
                        let _ = AutoServerBuilder::new(TokioExecutor::new())
                            .serve_connection(TokioIo::new(tls_stream), svc)
                            .await;
                    }
                } else {
                    let _ = AutoServerBuilder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tcp), svc)
                        .await;
                }
            });
        }
    });

    addr
}

fn spawn_h3_server(
    payload: Bytes,
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
) -> SocketAddr {
    let tls_cfg = make_tls_server_config(cert, key, &[b"h3"]);
    let quic_tls = QuicServerConfig::try_from(tls_cfg).expect("quic server tls");
    let server_cfg = quinn::ServerConfig::with_crypto(Arc::new(quic_tls));
    let endpoint = quinn::Endpoint::server(
        server_cfg,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
    )
    .expect("h3 endpoint");
    let addr = endpoint.local_addr().expect("h3 local addr");

    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let payload = payload.clone();
            tokio::spawn(async move {
                let Ok(conn) = incoming.await else {
                    return;
                };
                let Ok(mut h3_conn) =
                    h3::server::Connection::new(h3_quinn::Connection::new(conn)).await
                else {
                    return;
                };
                while let Ok(Some(resolver)) = h3_conn.accept().await {
                    let payload = payload.clone();
                    tokio::spawn(async move {
                        let Ok((req, mut stream)) = resolver.resolve_request().await else {
                            return;
                        };
                        let range = parse_req_range(req.headers(), payload.len());
                        let (status, slice, content_range) = if let Some((s, e)) = range {
                            (
                                StatusCode::PARTIAL_CONTENT,
                                payload.slice(s..=e),
                                Some(format!("bytes {s}-{e}/{}", payload.len())),
                            )
                        } else {
                            (StatusCode::OK, payload.clone(), None)
                        };
                        let mut rb = Response::builder()
                            .status(status)
                            .header(http::header::ETAG, "\"etag-h3\"")
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_LENGTH, slice.len().to_string());
                        if let Some(cr) = content_range {
                            rb = rb.header(http::header::CONTENT_RANGE, cr);
                        }
                        let resp = rb.body(()).expect("h3 resp");
                        if stream.send_response(resp).await.is_ok() {
                            if *req.method() != Method::HEAD {
                                let _ = stream.send_data(slice).await;
                            }
                            let _ = stream.finish().await;
                        }
                    });
                }
            });
        }
    });

    addr
}

struct StaticHostResolver {
    target_ip: IpAddr,
    calls: AtomicUsize,
}

impl DnsResolver for StaticHostResolver {
    fn resolve<'a>(
        &'a self,
        _host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let addr = SocketAddr::new(self.target_ip, port);
        Box::pin(async move { Ok(vec![addr]) })
    }
}

#[tokio::test]
async fn h1_h2_probe_405_fallback_and_ranged_streams_work() {
    let payload = Bytes::from((0..8192u32).map(|i| (i % 251) as u8).collect::<Vec<_>>());

    // 1. H1.1 normal HEAD + 405 fallback to GET Range: bytes=0-0.
    let h1_addr = spawn_http_server(payload.clone(), None, false, None, false).await;
    let h1_405_addr = spawn_http_server(payload.clone(), None, true, None, false).await;
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");

    let probe_h1 = transport
        .probe(ProbeRequest {
            url: format!("http://{h1_addr}/file.bin"),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect("h1 probe");
    assert_eq!(probe_h1.protocol, ProtocolKind::H1);
    assert_eq!(probe_h1.total_bytes, Some(8192));
    assert!(probe_h1.accept_ranges);
    assert_eq!(probe_h1.etag.as_deref(), Some("\"etag-v1\""));
    assert_eq!(
        probe_h1.content_disposition.as_deref(),
        Some("release bundle.bin")
    );

    let probe_405 = transport
        .probe(ProbeRequest {
            url: format!("http://{h1_405_addr}/file.bin"),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect("h1 405->Range fallback probe");
    assert_eq!(probe_405.total_bytes, Some(8192));
    assert!(probe_405.accept_ranges);

    // 2. HTTPS/H2 with local rcgen cert + ranged stream bit-for-bit check.
    let (cert, key) = make_cert(&["localhost", "127.0.0.1"]);
    let tls_cfg = make_tls_server_config(cert.clone(), key, &[b"h2", b"http/1.1"]);
    let h2_addr = spawn_http_server(payload.clone(), Some(tls_cfg), false, None, false).await;

    let h2_transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![cert]),
        ..TransportConfig::default()
    })
    .expect("h2 transport");

    let probe_h2 = h2_transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/file.bin", h2_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect("h2 probe");
    assert_eq!(probe_h2.protocol, ProtocolKind::H2);
    assert_eq!(probe_h2.total_bytes, Some(8192));

    let stream = h2_transport
        .open_range_stream(RangeRequest {
            url: format!("https://localhost:{}/file.bin", h2_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            range: Some((1024, 4095)),
            if_range: Some("\"etag-v1\"".to_owned()),
        })
        .await
        .expect("h2 range stream");
    assert_eq!(stream.negotiated_protocol(), ProtocolKind::H2);
    assert_eq!(stream.status_code(), 206);
    let body = drain_stream(stream).await;
    assert_eq!(body.as_slice(), &payload[1024..=4095]);
}

#[tokio::test]
async fn h3_prefer_and_alt_svc_upgrade_work_over_local_quic() {
    let payload = Bytes::from(
        (0..16_384u32)
            .map(|i| u8::try_from((i * 7) % 256).expect("u8"))
            .collect::<Vec<_>>(),
    );
    let (cert, key) = make_cert(&["localhost", "127.0.0.1"]);
    let key_clone = key.clone_key();

    let h3_addr = spawn_h3_server(payload.clone(), cert.clone(), key);
    let tls_cfg = make_tls_server_config(cert.clone(), key_clone, &[b"h2", b"http/1.1"]);
    let h2_addr = spawn_http_server(
        payload.clone(),
        Some(tls_cfg),
        false,
        Some(format!("h3=\":{}\"; ma=3600", h3_addr.port())),
        false,
    )
    .await;

    let transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![cert]),
        ..TransportConfig::default()
    })
    .expect("h3 transport");

    // 1. Direct H3 Prefer probe + ranged stream.
    let p_h3 = transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/asset.bin", h3_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Prefer,
        })
        .await
        .expect("h3 probe");
    assert_eq!(p_h3.protocol, ProtocolKind::H3);
    assert_eq!(p_h3.total_bytes, Some(16_384));

    let s_h3 = transport
        .open_range_stream(RangeRequest {
            url: format!("https://localhost:{}/asset.bin", h3_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Prefer,
            range: Some((500, 2047)),
            if_range: None,
        })
        .await
        .expect("h3 stream");
    assert_eq!(s_h3.negotiated_protocol(), ProtocolKind::H3);
    assert_eq!(drain_stream(s_h3).await.as_slice(), &payload[500..=2047]);

    // 2. Http3Mode::Auto learns Alt-Svc on H2 request #1, then upgrades request #2 to H3!
    let p1 = transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/asset.bin", h2_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Auto,
        })
        .await
        .expect("auto #1 h2");
    assert_eq!(p1.protocol, ProtocolKind::H2);

    let p2 = transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/asset.bin", h2_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Auto,
        })
        .await
        .expect("auto #2 upgraded to h3");
    assert_eq!(p2.protocol, ProtocolKind::H3);
}

#[tokio::test]
async fn udp_blocked_h3_falls_back_via_happy_eyeballs_and_trips_circuit_breaker() {
    let payload = Bytes::from_static(b"hello-from-h2-fallback");
    let (cert, key) = make_cert(&["localhost", "127.0.0.1"]);
    let tls_cfg = make_tls_server_config(cert.clone(), key, &[b"h2", b"http/1.1"]);

    // Blackhole UDP socket that silently drops every QUIC Initial packet.
    let blackhole_udp = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind blackhole udp");
    let blackhole_port = blackhole_udp.local_addr().expect("udp addr").port();
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while blackhole_udp.recv_from(&mut buf).await.is_ok() {}
    });

    let h2_addr = spawn_http_server(
        payload.clone(),
        Some(tls_cfg),
        false,
        Some(format!("h3=\":{blackhole_port}\"; ma=3600")),
        false,
    )
    .await;

    let transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![cert]),
        happy_eyeballs_stagger: Duration::from_millis(200),
        ..TransportConfig::default()
    })
    .expect("transport");

    // Learn Alt-Svc pointing to blackholed UDP port.
    let _ = transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/file", h2_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Auto,
        })
        .await
        .expect("seed alt-svc");

    // Request #2 races H3 (blackholed) against H2 after 200 ms stagger -> falls back to H2 & trips circuit breaker!
    let t0 = Instant::now();
    let resp = transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/file", h2_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Auto,
        })
        .await
        .expect("happy eyeballs fallback");
    assert_eq!(resp.protocol, ProtocolKind::H2);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "fallback took too long: {:?}",
        t0.elapsed()
    );
    assert!(
        transport
            .h3_driver()
            .is_circuit_open("localhost", blackhole_port),
        "H3 circuit breaker must be tripped after UDP-blocked fallback"
    );

    // Request #3 skips H3 immediately (< 150 ms) because circuit breaker is open!
    // The best of several: with the stagger of 200 ms none of them could be that quick, and a busy
    // test machine delays one of them, but not all.
    let mut best = Duration::MAX;
    for _ in 0..8 {
        let t1 = Instant::now();
        let resp2 = transport
            .probe(ProbeRequest {
                url: format!("https://localhost:{}/file", h2_addr.port()),
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: None,
                allow_private_network: true,
                http3_mode: Http3Mode::Auto,
            })
            .await
            .expect("circuit breaker bypass");
        best = best.min(t1.elapsed());
        assert_eq!(resp2.protocol, ProtocolKind::H2);
    }
    assert!(
        best < Duration::from_millis(150),
        "circuit breaker should skip H3 stagger immediately, took {best:?}"
    );
}

async fn spawn_http_connect_proxy(
    expected_auth_header: &'static str,
    saw_auth: Arc<AtomicUsize>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
    let addr = listener.local_addr().expect("proxy addr");

    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                break;
            };
            let saw_auth = Arc::clone(&saw_auth);
            tokio::spawn(async move {
                let mut req_buf = Vec::new();
                while !req_buf.ends_with(b"\r\n\r\n") && req_buf.len() < 8192 {
                    let mut b = [0u8; 1];
                    if client.read(&mut b).await.unwrap_or(0) == 0 {
                        return;
                    }
                    req_buf.push(b[0]);
                }
                let text = String::from_utf8_lossy(&req_buf);
                let first_line = text.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("");
                if method != "CONNECT" {
                    let _ = client
                        .write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n")
                        .await;
                    return;
                }
                let has_valid_auth = text.lines().any(|line| {
                    line.to_ascii_lowercase()
                        .starts_with("proxy-authorization:")
                        && line.contains(expected_auth_header)
                });
                if !has_valid_auth {
                    let _ = client
                        .write_all(b"HTTP/1.1 407 Proxy Auth Required\r\n\r\n")
                        .await;
                    return;
                }
                saw_auth.fetch_add(1, Ordering::SeqCst);

                let Ok(mut upstream) = TcpStream::connect(target).await else {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                    return;
                };
                if client
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .is_ok()
                {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
            });
        }
    });

    addr
}

async fn spawn_local_socks5_proxy(redirect_domain_to: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind socks5");
    let addr = listener.local_addr().expect("socks5 addr");

    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let Ok(auth) = Socks5ServerProtocol::start(stream)
                    .negotiate_auth(&[NoAuthentication])
                    .await
                else {
                    return;
                };
                let proto = auth.finish_auth();
                let Ok((proto, _cmd, target_addr)) = proto.read_command().await else {
                    return;
                };
                // Resolve test domain `public-proxy.example` locally inside proxy (proves socks5h domain ATYP!).
                let dial_target = match target_addr {
                    TargetAddr::Domain(ref host, _) if host == "public-proxy.example" => {
                        redirect_domain_to
                    }
                    TargetAddr::Ip(ip_addr) => ip_addr,
                    TargetAddr::Domain(host, port) => {
                        let Ok(mut it) = tokio::net::lookup_host((host.as_str(), port)).await
                        else {
                            return;
                        };
                        let Some(first) = it.next() else {
                            return;
                        };
                        first
                    }
                };
                let Ok(mut upstream) = TcpStream::connect(dial_target).await else {
                    return;
                };
                let Ok(mut client) = proto.reply_success(dial_target).await else {
                    return;
                };
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            });
        }
    });

    addr
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn direct_and_proxy_mode_ssrf_and_http_connect_and_socks5h_tunnels_work() {
    let payload = Bytes::from_static(b"proxied-payload-verified-1234567890");
    let (cert, key) = make_cert(&["localhost", "127.0.0.1", "public-proxy.example"]);
    let tls_cfg = make_tls_server_config(cert.clone(), key, &[b"h2", b"http/1.1"]);

    // Origin also asserts Proxy-Authorization NEVER leaks to origin server!
    let origin_saw_proxy_auth = Arc::new(AtomicUsize::new(0));
    let origin_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind origin");
    let origin_addr = origin_listener.local_addr().expect("origin addr");
    let acceptor = TlsAcceptor::from(tls_cfg);
    {
        let payload = payload.clone();
        let origin_saw_proxy_auth = Arc::clone(&origin_saw_proxy_auth);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = origin_listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let payload = payload.clone();
                let origin_saw_proxy_auth = Arc::clone(&origin_saw_proxy_auth);
                tokio::spawn(async move {
                    if let Ok(tls_stream) = acceptor.accept(tcp).await {
                        let svc = service_fn(move |req: Request<Incoming>| {
                            let payload = payload.clone();
                            let origin_saw_proxy_auth = Arc::clone(&origin_saw_proxy_auth);
                            async move {
                                if req
                                    .headers()
                                    .contains_key(http::header::PROXY_AUTHORIZATION)
                                {
                                    origin_saw_proxy_auth.fetch_add(1, Ordering::SeqCst);
                                }
                                Ok::<_, Infallible>(build_file_response(
                                    req.method(),
                                    req.headers(),
                                    &payload,
                                    "\"etag-proxy\"",
                                    false,
                                    None,
                                    false,
                                ))
                            }
                        });
                        let _ = AutoServerBuilder::new(TokioExecutor::new())
                            .serve_connection(TokioIo::new(tls_stream), svc)
                            .await;
                    }
                });
            }
        });
    }

    let transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![cert]),
        ..TransportConfig::default()
    })
    .expect("transport");

    // 1. Direct-mode SSRF blocks loopback, cloud metadata, and IPv4-mapped IPv6 before dialing.
    for blocked_url in [
        format!("https://127.0.0.1:{}/secret", origin_addr.port()),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
        format!("http://[::ffff:127.0.0.1]:{}/secret", origin_addr.port()),
        "http://evil.localhost/secret".to_owned(),
    ] {
        let err = transport
            .probe(ProbeRequest {
                url: blocked_url.clone(),
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: None,
                allow_private_network: false,
                http3_mode: Http3Mode::Disabled,
            })
            .await
            .expect_err("direct SSRF must fail");
        assert!(
            matches!(err, NetError::SsrfBlocked(_)),
            "expected SsrfBlocked for {blocked_url}, got {err:?}"
        );
    }

    // 2. Local HTTP CONNECT proxy on 127.0.0.1 with Proxy-Authorization.
    let proxy_saw_auth = Arc::new(AtomicUsize::new(0));
    let connect_proxy_addr =
        spawn_http_connect_proxy("Basic dXNlcjpwYXNz", Arc::clone(&proxy_saw_auth)).await;
    let http_proxy = ProxySpec {
        scheme: ProxyScheme::Http,
        host: "127.0.0.1".to_owned(),
        port: connect_proxy_addr.port(),
        username: Some("user".to_owned()),
        password: Some(Redacted::new("pass".to_owned())),
    };

    // Proxy-mode SSRF MUST still block literal private/loopback/metadata/localhost targets when allow_private_network = false!
    for blocked_target in [
        format!("https://127.0.0.1:{}/secret", origin_addr.port()),
        "https://169.254.169.254/latest".to_owned(),
        "https://sub.localhost/secret".to_owned(),
    ] {
        let err = transport
            .probe(ProbeRequest {
                url: blocked_target.clone(),
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: Some(http_proxy.clone()),
                allow_private_network: false,
                http3_mode: Http3Mode::Disabled,
            })
            .await
            .expect_err("proxy-mode SSRF must fail");
        assert!(
            matches!(err, NetError::SsrfBlocked(_)),
            "expected proxy-mode SsrfBlocked for {blocked_target}, got {err:?}"
        );
    }

    // Allowed HTTPS request through HTTP CONNECT proxy succeeds, auth hits proxy and NEVER origin.
    let stream = transport
        .open_range_stream(RangeRequest {
            url: format!("https://localhost:{}/file", origin_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: Some(http_proxy),
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            range: None,
            if_range: None,
        })
        .await
        .expect("CONNECT proxy download");
    assert_eq!(drain_stream(stream).await.as_slice(), payload.as_ref());
    assert_eq!(proxy_saw_auth.load(Ordering::SeqCst), 1);
    assert_eq!(origin_saw_proxy_auth.load(Ordering::SeqCst), 0);

    // 3. Local SOCKS5h proxy on 127.0.0.1: resolves `public-proxy.example` inside proxy (no local DNS leak!)
    //    even with allow_private_network = false, while still blocking literal 127.0.0.1 / metadata targets.
    let socks_addr = spawn_local_socks5_proxy(origin_addr).await;
    let socks5h_proxy = ProxySpec {
        scheme: ProxyScheme::Socks5h,
        host: "127.0.0.1".to_owned(),
        port: socks_addr.port(),
        username: None,
        password: None,
    };

    let blocked_socks = transport
        .probe(ProbeRequest {
            url: "https://127.0.0.1/secret".to_owned(),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: Some(socks5h_proxy.clone()),
            allow_private_network: false,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err("socks5h literal loopback blocked");
    assert!(matches!(blocked_socks, NetError::SsrfBlocked(_)));

    let socks_stream = transport
        .open_range_stream(RangeRequest {
            url: format!("https://public-proxy.example:{}/file", origin_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: Some(socks5h_proxy),
            allow_private_network: false,
            http3_mode: Http3Mode::Disabled,
            range: None,
            if_range: None,
        })
        .await
        .expect("socks5h download via domain ATYP");
    assert_eq!(
        drain_stream(socks_stream).await.as_slice(),
        payload.as_ref()
    );
}

struct RebindToLoopback;

impl DnsResolver for RebindToLoopback {
    fn resolve<'a>(
        &'a self,
        _host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        Box::pin(async move {
            Ok(vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), port),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            ])
        })
    }
}

#[tokio::test]
async fn dns_rebinding_toctou_single_resolve_and_mixed_private_record_blocked() {
    let payload = Bytes::from_static(b"single-resolve-ok");
    let server_addr = spawn_http_server(payload.clone(), None, false, None, false).await;

    // 1. Proves SecureRawConnector invokes DnsResolver strictly ONCE per connection (zero TOCTOU re-resolve).
    let counting = Arc::new(StaticHostResolver {
        target_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        calls: AtomicUsize::new(0),
    });
    let transport_once =
        SecureHttpTransport::with_resolver(counting.clone(), TransportConfig::default())
            .expect("transport");
    let stream = transport_once
        .open_range_stream(RangeRequest {
            url: format!("http://rebind-test.example:{}/file", server_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            range: None,
            if_range: None,
        })
        .await
        .expect("single resolve request");
    assert_eq!(drain_stream(stream).await.as_slice(), payload.as_ref());
    assert_eq!(
        counting.calls.load(Ordering::SeqCst),
        1,
        "DNS resolver MUST be called exactly once per TCP dial"
    );

    // 2. DNS resolver returning a private IP for a public-looking hostname is blocked with SsrfBlocked.
    let transport_strict =
        SecureHttpTransport::with_resolver(Arc::new(RebindToLoopback), TransportConfig::default())
            .expect("strict transport");
    let err = transport_strict
        .probe(ProbeRequest {
            url: "http://evil-rebind.example/file".to_owned(),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: false,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err("rebound private record must be blocked");
    assert!(matches!(err, NetError::SsrfBlocked(_)));
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn manual_redirects_strip_cross_origin_secrets_and_enforce_policies() {
    // Destination origin (different port => different origin): inspects received headers.
    let dest_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dest");
    let dest_addr = dest_listener.local_addr().expect("addr dest");
    let leaked_secrets = Arc::new(AtomicUsize::new(0));
    let saw_range_and_if_range = Arc::new(AtomicUsize::new(0));
    let saw_trimmed_referer = Arc::new(AtomicUsize::new(0));
    let expected_origin_ref = Arc::new(std::sync::Mutex::new(String::new()));
    {
        let leaked = Arc::clone(&leaked_secrets);
        let range_ok = Arc::clone(&saw_range_and_if_range);
        let ref_ok = Arc::clone(&saw_trimmed_referer);
        let exp_ref = Arc::clone(&expected_origin_ref);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = dest_listener.accept().await else {
                    break;
                };
                let leaked = Arc::clone(&leaked);
                let range_ok = Arc::clone(&range_ok);
                let ref_ok = Arc::clone(&ref_ok);
                let exp_ref = Arc::clone(&exp_ref);
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let leaked = Arc::clone(&leaked);
                        let range_ok = Arc::clone(&range_ok);
                        let ref_ok = Arc::clone(&ref_ok);
                        let exp_ref = Arc::clone(&exp_ref);
                        async move {
                            let h = req.headers();
                            if h.contains_key(http::header::AUTHORIZATION)
                                || h.contains_key(http::header::COOKIE)
                                || h.contains_key("x-api-key")
                                || h.contains_key("x-custom-secret")
                            {
                                leaked.fetch_add(1, Ordering::SeqCst);
                            }
                            let got_ref =
                                h.get(http::header::REFERER).and_then(|v| v.to_str().ok());
                            let want_ref = exp_ref.lock().expect("exp_ref lock").clone();
                            if got_ref == Some(want_ref.as_str()) {
                                ref_ok.fetch_add(1, Ordering::SeqCst);
                            }
                            if h.get(http::header::RANGE).and_then(|v| v.to_str().ok())
                                == Some("bytes=0-15")
                                && h.get(http::header::IF_RANGE).and_then(|v| v.to_str().ok())
                                    == Some("\"etag-redir\"")
                            {
                                range_ok.fetch_add(1, Ordering::SeqCst);
                            }
                            let body = Bytes::from_static(b"0123456789abcdef");
                            Ok::<_, Infallible>(
                                Response::builder()
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(http::header::CONTENT_RANGE, "bytes 0-15/64")
                                    .header(http::header::CONTENT_LENGTH, "16")
                                    .body(Full::new(body))
                                    .expect("resp"),
                            )
                        }
                    });
                    let _ = AutoServerBuilder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tcp), svc)
                        .await;
                });
            }
        });
    }

    // Source origin: serves 307 -> dest, 302 -> file://, 302 -> loop, 302 -> >10 hops.
    let source_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind source");
    let source_addr = source_listener.local_addr().expect("addr source");
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = source_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| async move {
                    let path = req.uri().path();
                    let resp = if path == "/cross" {
                        Response::builder()
                            .status(StatusCode::TEMPORARY_REDIRECT)
                            .header(
                                http::header::LOCATION,
                                format!("http://127.0.0.1:{}/target", dest_addr.port()),
                            )
                            .body(Full::new(Bytes::new()))
                            .expect("307")
                    } else if path == "/file-scheme" {
                        Response::builder()
                            .status(StatusCode::FOUND)
                            .header(http::header::LOCATION, "file:///etc/passwd")
                            .body(Full::new(Bytes::new()))
                            .expect("file")
                    } else if path == "/loop-a" {
                        Response::builder()
                            .status(StatusCode::FOUND)
                            .header(http::header::LOCATION, "/loop-b")
                            .body(Full::new(Bytes::new()))
                            .expect("loop-a")
                    } else if path == "/loop-b" {
                        Response::builder()
                            .status(StatusCode::FOUND)
                            .header(http::header::LOCATION, "/loop-a")
                            .body(Full::new(Bytes::new()))
                            .expect("loop-b")
                    } else if let Some(n_str) = path.strip_prefix("/hop/") {
                        let n: u32 = n_str.parse().unwrap_or(0);
                        Response::builder()
                            .status(StatusCode::FOUND)
                            .header(http::header::LOCATION, format!("/hop/{}", n + 1))
                            .body(Full::new(Bytes::new()))
                            .expect("hop")
                    } else {
                        Response::builder()
                            .status(StatusCode::NOT_FOUND)
                            .body(Full::new(Bytes::new()))
                            .expect("404")
                    };
                    Ok::<_, Infallible>(resp)
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tcp), svc)
                    .await;
            });
        }
    });

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");

    // 1. Cross-origin 307 strips Authorization/Cookie/X-Api-Key while preserving Range + If-Range.
    let mut headers = BTreeMap::new();
    headers.insert(
        "Authorization".to_owned(),
        Redacted::new("Bearer top-secret".to_owned()),
    );
    headers.insert("Cookie".to_owned(), Redacted::new("sid=xyz".to_owned()));
    headers.insert("X-Api-Key".to_owned(), Redacted::new("api-key".to_owned()));
    headers.insert(
        "X-Custom-Secret".to_owned(),
        Redacted::new("custom-session".to_owned()),
    );

    *expected_origin_ref.lock().expect("exp_ref lock") = format!("http://{source_addr}/");
    let stream = transport
        .open_range_stream(RangeRequest {
            url: format!("http://{source_addr}/cross"),
            referrer_url: Some(format!(
                "http://{source_addr}/private/page?token=supersecret#frag"
            )),
            headers,
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            range: Some((0, 15)),
            if_range: Some("\"etag-redir\"".to_owned()),
        })
        .await
        .expect("cross-origin 307 succeeds");
    assert_eq!(drain_stream(stream).await.as_slice(), b"0123456789abcdef");
    assert_eq!(
        leaked_secrets.load(Ordering::SeqCst),
        0,
        "CVE-2026-64684 violation: secret headers leaked across origins"
    );
    assert_eq!(saw_range_and_if_range.load(Ordering::SeqCst), 1);
    assert_eq!(
        saw_trimmed_referer.load(Ordering::SeqCst),
        1,
        "G-P3-2 violation: cross-origin redirect must trim Referer to origin only"
    );

    // 2. Non-HTTP scheme redirect blocked.
    let err_scheme = transport
        .probe(ProbeRequest {
            url: format!("http://{source_addr}/file-scheme"),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err("file:// redirect must fail");
    assert!(matches!(err_scheme, NetError::InvalidUrl(_)));

    // 3. Redirect loop blocked.
    let err_loop = transport
        .probe(ProbeRequest {
            url: format!("http://{source_addr}/loop-a"),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err("loop must fail");
    assert_eq!(err_loop, NetError::RedirectLoop);

    // 4. >10 redirect hops blocked.
    let err_hops = transport
        .probe(ProbeRequest {
            url: format!("http://{source_addr}/hop/0"),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err(">10 hops must fail");
    assert_eq!(err_hops, NetError::TooManyRedirects(10));

    // 5. HTTPS -> HTTP downgrade blocked by default.
    let (cert, key) = make_cert(&["localhost", "127.0.0.1"]);
    let tls_cfg = make_tls_server_config(cert.clone(), key, &[b"h2", b"http/1.1"]);
    let https_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind https");
    let https_addr = https_listener.local_addr().expect("https addr");
    let acc = TlsAcceptor::from(tls_cfg);
    tokio::spawn(async move {
        if let Ok((tcp, _)) = https_listener.accept().await
            && let Ok(tls_stream) = acc.accept(tcp).await
        {
            let svc = service_fn(move |_req: Request<Incoming>| async move {
                Ok::<_, Infallible>(
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(
                            http::header::LOCATION,
                            format!("http://127.0.0.1:{}/plain", dest_addr.port()),
                        )
                        .body(Full::new(Bytes::new()))
                        .expect("downgrade"),
                )
            });
            let _ = AutoServerBuilder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls_stream), svc)
                .await;
        }
    });

    let https_transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![cert]),
        ..TransportConfig::default()
    })
    .expect("https transport");
    let err_downgrade = https_transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/downgrade", https_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err("https -> http downgrade must fail");
    assert_eq!(err_downgrade, NetError::InsecureDowngrade);
}

#[tokio::test]
async fn invalid_tls_certs_are_rejected_and_smart_refresh_block0_is_strictly_bounded() {
    let payload_2mib = Bytes::from(
        (0..(2 * usize::try_from(BLOCK_SIZE).expect("usize")))
            .map(|i| u8::try_from((i * 13) % 251).expect("u8"))
            .collect::<Vec<_>>(),
    );

    // 1. Untrusted self-signed cert rejected with NetError::Tls (zero downloaded bytes).
    let (untrusted_cert, untrusted_key) = make_cert(&["localhost", "127.0.0.1"]);
    let (other_trusted_cert, _) = make_cert(&["other-ca.example"]);
    let tls_cfg = make_tls_server_config(untrusted_cert, untrusted_key, &[b"h2", b"http/1.1"]);
    let bad_tls_addr =
        spawn_http_server(payload_2mib.clone(), Some(tls_cfg), false, None, false).await;

    let strict_transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![other_trusted_cert]),
        timeouts: NetworkTimeouts::default(),
        ..TransportConfig::default()
    })
    .expect("strict transport");

    let err_untrusted = strict_transport
        .open_range_stream(RangeRequest {
            url: format!("https://localhost:{}/secret.bin", bad_tls_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            range: None,
            if_range: None,
        })
        .await;
    assert!(
        matches!(err_untrusted, Err(NetError::Tls(_))),
        "untrusted cert MUST fail with NetError::Tls"
    );

    // 2. Hostname mismatch rejected with NetError::Tls even when CA is trusted.
    let (mismatch_cert, mismatch_key) = make_cert(&["wrong-host.example"]);
    let tls_mismatch =
        make_tls_server_config(mismatch_cert.clone(), mismatch_key, &[b"h2", b"http/1.1"]);
    let mismatch_addr =
        spawn_http_server(payload_2mib.clone(), Some(tls_mismatch), false, None, false).await;

    let mismatch_transport = SecureHttpTransport::new(TransportConfig {
        tls_roots: TlsRootPolicy::CustomRoots(vec![mismatch_cert]),
        ..TransportConfig::default()
    })
    .expect("mismatch transport");
    let err_host = mismatch_transport
        .probe(ProbeRequest {
            url: format!("https://localhost:{}/file", mismatch_addr.port()),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
        })
        .await
        .expect_err("hostname mismatch must fail");
    assert!(
        matches!(err_host, NetError::Tls(_)),
        "expected NetError::Tls for hostname mismatch, got {err_host:?}"
    );

    // 3. Smart Refresh Block-0 verification fetch is strictly bounded to <= 1 MiB
    //    both when server obeys Range (206) AND when server ignores Range (200 OK).
    let range_addr = spawn_http_server(payload_2mib.clone(), None, false, None, false).await;
    let ignore_range_addr = spawn_http_server(payload_2mib.clone(), None, false, None, true).await;
    let plain_transport = SecureHttpTransport::new(TransportConfig::default()).expect("plain");

    for (label, addr) in [
        ("206-ranged", range_addr),
        ("200-ignored-range", ignore_range_addr),
    ] {
        let (probe, block0) = plain_transport
            .fetch_refresh_block0(
                ProbeRequest {
                    url: format!("http://{addr}/signed-url?sig=fresh"),
                    referrer_url: None,
                    headers: BTreeMap::new(),
                    proxy: None,
                    allow_private_network: true,
                    http3_mode: Http3Mode::Disabled,
                },
                CancellationToken::new(),
            )
            .await
            .expect("refresh block0 fetch");
        assert_eq!(probe.total_bytes, Some(2 * BLOCK_SIZE), "{label}");
        assert_eq!(
            block0.len(),
            usize::try_from(BLOCK_SIZE).expect("usize"),
            "{label}: Block-0 fetch must cap strictly at 1 MiB"
        );
        assert_eq!(
            block0.as_ref(),
            &payload_2mib[..usize::try_from(BLOCK_SIZE).expect("usize")],
            "{label}: Block-0 bytes must match"
        );
    }
}

#[tokio::test]
async fn vpn_kill_switch_blocks_missing_interface_with_zero_packets() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let _srv = tokio::spawn(async move {
        loop {
            let Ok((_sock, _)) = listener.accept().await else {
                break;
            };
            hits_srv.fetch_add(1, Ordering::SeqCst);
        }
    });

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    transport.set_network_binding(dm_platform::NetworkBindingPolicy {
        bind_interface: Some(dm_platform::NetworkInterface::by_name(
            "downdeck-nonexistent-tun99",
        )),
        vpn_kill_switch: true,
    });

    let err = transport
        .probe(ProbeRequest {
            url: format!("http://{addr}/secret.bin"),
            referrer_url: None,
            headers: BTreeMap::new(),
            proxy: None,
            allow_private_network: true,
            http3_mode: Http3Mode::Auto,
        })
        .await
        .expect_err("kill-switch must block missing NIC");
    assert!(
        matches!(err, NetError::VpnKillSwitchTriggered(_)),
        "expected VpnKillSwitchTriggered, got {err:?}"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "VPN kill-switch must send ZERO packets onto default route"
    );
}

/// Regression (Phase 5 hardening): the DoH resolver built by `set_dns_mode` must share the
/// transport's *live* binding policy, so a later `set_network_binding` immediately governs DoH
/// sockets. Detached policy => this would dial 1.1.1.1 instead of failing closed.
#[tokio::test]
async fn doh_resolver_shares_live_binding_policy_with_transport() {
    use dm_net::DnsMode;

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    transport
        .set_dns_mode(DnsMode::cloudflare())
        .expect("enable DoH");
    // Arm the kill-switch AFTER DoH was installed (live update, no transport rebuild).
    transport.set_network_binding(dm_platform::NetworkBindingPolicy {
        bind_interface: Some(dm_platform::NetworkInterface::by_name(
            "downdeck-nonexistent-tun99",
        )),
        vpn_kill_switch: true,
    });

    let started = std::time::Instant::now();
    let err = transport
        .resolver()
        .resolve("doh-kill-switch.example", 443)
        .await
        .expect_err("armed kill-switch must stop DoH lookups");
    let text = err.to_string().to_ascii_lowercase();
    assert!(
        text.contains("kill-switch") || text.contains("kill switch"),
        "DoH must fail closed on the kill-switch, got: {err}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "fail-closed must be immediate (no DoH dial attempt)"
    );
}

/// Answers by path: `/to/<host>` redirects to `http://<host>:<port>/file`, the rest is a file.
/// Returns the address and the `Host` of every request.
async fn spawn_redirecting_server() -> (SocketAddr, Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hosts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = Arc::clone(&hosts);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = text.split(' ').nth(1).unwrap_or_default();
            let host = text
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("host: ")
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            log.lock().expect("log").push(host);
            let answer = match path.strip_prefix("/to/") {
                Some(target) => format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{target}:{}/file\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n",
                    addr.port()
                ),
                None => {
                    "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_owned()
                }
            };
            let _ = socket.write_all(answer.as_bytes()).await;
        }
    });
    (addr, hosts)
}

/// Resolves every name to loopback and records which names were asked for.
#[derive(Default)]
struct RecordingResolver(std::sync::Mutex<Vec<String>>);

impl DnsResolver for RecordingResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        self.0.lock().expect("names").push(host.to_owned());
        Box::pin(async move { Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))]) })
    }
}

/// Task 4.5: a host outside the list is neither looked up nor contacted, whether the first URL or
/// a redirect names it, and for every kind of request.
#[tokio::test]
async fn allowed_hosts_bound_the_first_url_and_every_redirect() {
    let (addr, hosts) = spawn_redirecting_server().await;
    let port = addr.port();
    let resolver = Arc::new(RecordingResolver::default());
    let open = SecureHttpTransport::with_resolver(
        Arc::clone(&resolver) as Arc<dyn DnsResolver>,
        TransportConfig::default(),
    )
    .expect("transport");
    let list = ["Example.com", "cdn.example.net"].map(str::to_owned);
    let confined = open.confined_to(dm_net::AllowedHosts::new(&list).expect("list"));

    let probe = |transport: SecureHttpTransport, url: String| async move {
        transport
            .probe(ProbeRequest {
                url,
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: None,
                allow_private_network: true,
                http3_mode: Http3Mode::Disabled,
            })
            .await
    };
    let contacted = || std::mem::take(&mut *hosts.lock().expect("log"));
    let looked_up = || std::mem::take(&mut *resolver.0.lock().expect("names"));

    // Listed hosts work in any case, directly and through a redirect.
    for (url, seen) in [
        (
            format!("http://EXAMPLE.com:{port}/file"),
            vec!["example.com"],
        ),
        (
            format!("http://example.com:{port}/to/CDN.example.net"),
            vec!["example.com", "cdn.example.net"],
        ),
    ] {
        probe(confined.clone(), url.clone()).await.expect(&url);
        assert_eq!(
            contacted(),
            seen.iter()
                .map(|h| format!("{h}:{port}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(looked_up(), seen);
    }

    // Other hosts as the first URL: nothing happens on the network.
    for host in [
        "other.example",
        "sub.example.com",
        "example.com.evil.test",
        "evilexample.com",
        "example.com.",
        "example.net",
        "127.0.0.1",
        "[::1]",
        "example.com@other.example",
    ] {
        let err = probe(confined.clone(), format!("http://{host}:{port}/file"))
            .await
            .expect_err(host);
        assert!(matches!(err, NetError::SsrfBlocked(_)), "{host}: {err:?}");
    }
    assert_eq!((contacted(), looked_up()), (vec![], vec![]));

    // As a redirect target: one request to the listed host, none to the other.
    for host in [
        "other.example",
        "sub.example.com",
        "example.com.evil.test",
        "127.0.0.1",
    ] {
        let url = format!("http://example.com:{port}/to/{host}");
        let err = probe(confined.clone(), url.clone()).await.expect_err(host);
        assert!(err.to_string().contains("allowed hosts"), "{host}: {err}");
        let stream = confined
            .open_range_stream(RangeRequest {
                url,
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: None,
                allow_private_network: true,
                http3_mode: Http3Mode::Disabled,
                range: Some((0, 1)),
                if_range: None,
            })
            .await;
        assert!(matches!(stream, Err(NetError::SsrfBlocked(_))), "{host}");
        assert_eq!(
            contacted(),
            vec![format!("example.com:{port}"); 2],
            "{host}"
        );
        assert_eq!(looked_up(), vec!["example.com"; 2], "{host}");
    }
    // The original transport is not limited.
    probe(open, format!("http://example.com:{port}/to/other.example"))
        .await
        .expect("no list");
    assert_eq!(looked_up(), ["example.com", "other.example"]);

    // An empty list allows nothing.
    let closed = confined.confined_to(dm_net::AllowedHosts::none());
    let err = probe(closed, format!("http://example.com:{port}/file")).await;
    assert!(matches!(err, Err(NetError::SsrfBlocked(_))));
}

/// Addresses are compared as addresses, however they are written.
#[test]
fn allowed_hosts_compare_addresses_by_value() {
    let list = ["127.0.0.1", "2001:DB8:0:0::1"].map(str::to_owned);
    let hosts = dm_net::AllowedHosts::new(&list).expect("list");
    let check = |url: &str| hosts.check(&url::Url::parse(url).expect("url")).is_ok();
    for good in [
        "http://127.0.0.1/",
        "http://0x7f.1/",
        "http://[2001:db8::1]:81/",
    ] {
        assert!(check(good), "{good}");
    }
    for bad in [
        "http://127.0.0.2/",
        "http://[::1]/",
        "http://[::ffff:127.0.0.1]/",
    ] {
        assert!(!check(bad), "{bad}");
    }
}
