use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use bytes::{Buf as _, Bytes};
use dm_core::error::NetError;
use dm_core::traits::{BoxFuture, ByteChunkStream, DnsResolver};
use dm_platform::NetworkBindingPolicy;
use dm_protocol::Redacted;
use dm_protocol::v1::ProtocolKind;
use h3::client::RequestStream;
use h3_quinn::BidiStream;
use http::header::{HeaderName, HeaderValue};
use http::{Method, Request};
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig as QuinnClientConfig, Endpoint, TransportConfig};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::connector::{TlsRootPolicy, build_rustls_client_config};
use crate::dns::resolve_and_validate;
use crate::h1_h2::{NetworkTimeouts, RawHttpResponse};
use crate::headers::{AltSvcH3, enforce_response_header_bounds};
use crate::redirect::referrer_for;

/// Per-`(host, port)` HTTP/3 circuit-breaker duration (`30 minutes`).
pub const H3_CIRCUIT_BREAKER_TTL: Duration = Duration::from_mins(30);
/// Default Happy Eyeballs stagger giving H3 a `250 ms` head start over H2/H1.1.
pub const DEFAULT_HAPPY_EYEBALLS_STAGGER: Duration = Duration::from_millis(250);
/// Hard cap on cached `Alt-Svc` and circuit-breaker entries to bound memory.
const MAX_CACHE_ENTRIES: usize = 1024;

#[derive(Debug, Clone, Copy)]
struct AltSvcEntry {
    h3_port: u16,
    expires_at: Instant,
}

/// Isolated HTTP/3 (`quinn 0.11.12` + `h3 0.0.9` + `h3-quinn 0.0.12`) driver
/// with single-resolve SSRF enforcement, `Alt-Svc` caching, and a `30-min`
/// per-`(host, port)` circuit breaker.
///
/// Always compiled with `aws-lc-rs` (never `ring`) and isolated behind
/// [`crate::SecureHttpTransport`] so Phase 1 stability never blocks on `h3` 1.0.
#[derive(Clone)]
pub struct QuinnH3Driver {
    resolver: Arc<dyn DnsResolver>,
    roots: TlsRootPolicy,
    timeouts: NetworkTimeouts,
    binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
    circuit_breaker_ttl: Duration,
    alt_svc_cache: Arc<RwLock<HashMap<(String, u16), AltSvcEntry>>>,
    circuit_breaker: Arc<RwLock<HashMap<(String, u16), Instant>>>,
}

impl QuinnH3Driver {
    pub fn new(
        resolver: Arc<dyn DnsResolver>,
        roots: TlsRootPolicy,
        timeouts: NetworkTimeouts,
    ) -> Self {
        Self::with_binding_policy(
            resolver,
            roots,
            timeouts,
            Arc::new(RwLock::new(NetworkBindingPolicy::default())),
        )
    }

    pub fn with_binding_policy(
        resolver: Arc<dyn DnsResolver>,
        roots: TlsRootPolicy,
        timeouts: NetworkTimeouts,
        binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
    ) -> Self {
        Self {
            resolver,
            roots,
            timeouts,
            binding_policy,
            circuit_breaker_ttl: H3_CIRCUIT_BREAKER_TTL,
            alt_svc_cache: Arc::new(RwLock::new(HashMap::new())),
            circuit_breaker: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Records a validated same-host `Alt-Svc: h3=":port"; ma=...` hint.
    pub fn record_alt_svc(&self, host: &str, origin_port: u16, hint: AltSvcH3) {
        let key = (host.to_ascii_lowercase(), origin_port);
        let expires_at = Instant::now() + Duration::from_secs(hint.max_age_secs);
        if let Ok(mut guard) = self.alt_svc_cache.write() {
            if guard.len() >= MAX_CACHE_ENTRIES && !guard.contains_key(&key) {
                let now = Instant::now();
                guard.retain(|_, v| v.expires_at > now);
                if guard.len() >= MAX_CACHE_ENTRIES {
                    guard.clear();
                }
            }
            guard.insert(
                key,
                AltSvcEntry {
                    h3_port: hint.port,
                    expires_at,
                },
            );
        }
    }

    /// Returns a cached fresh H3 UDP port if `Alt-Svc` was observed for `(host, origin_port)`.
    pub fn cached_h3_port(&self, host: &str, origin_port: u16) -> Option<u16> {
        let key = (host.to_ascii_lowercase(), origin_port);
        let now = Instant::now();
        if let Ok(guard) = self.alt_svc_cache.read()
            && let Some(entry) = guard.get(&key)
            && entry.expires_at > now
        {
            return Some(entry.h3_port);
        }
        None
    }

    /// Returns `true` if H3 is currently bypassed for `(host, port)`.
    pub fn is_circuit_open(&self, host: &str, port: u16) -> bool {
        let key = (host.to_ascii_lowercase(), port);
        let now = Instant::now();
        if let Ok(guard) = self.circuit_breaker.read()
            && let Some(&until) = guard.get(&key)
        {
            return until > now;
        }
        false
    }

    /// Trips the `30-min` H3 circuit breaker for `(host, port)`.
    pub fn trip_circuit_breaker(&self, host: &str, port: u16) {
        let key = (host.to_ascii_lowercase(), port);
        let until = Instant::now() + self.circuit_breaker_ttl;
        if let Ok(mut guard) = self.circuit_breaker.write() {
            if guard.len() >= MAX_CACHE_ENTRIES && !guard.contains_key(&key) {
                let now = Instant::now();
                guard.retain(|_, &mut exp| exp > now);
                if guard.len() >= MAX_CACHE_ENTRIES {
                    guard.clear();
                }
            }
            guard.insert(key, until);
        }
    }

    async fn connect_quic(
        &self,
        sni_host: &str,
        udp_port: u16,
        allow_private_network: bool,
        cancel: &CancellationToken,
    ) -> Result<(Endpoint, quinn::Connection), NetError> {
        let policy = self
            .binding_policy
            .read()
            .map_or_else(|_| NetworkBindingPolicy::default(), |g| g.clone());
        if policy.bind_interface.is_some() {
            // Never leak unbound QUIC/UDP packets onto the default route when NIC binding is active.
            if policy.vpn_kill_switch {
                return Err(NetError::VpnKillSwitchTriggered(
                    "HTTP/3 UDP disabled while VPN kill-switch & NIC binding are active".to_owned(),
                ));
            }
            return Err(NetError::Transport(
                "HTTP/3 UDP skipped because outbound NIC binding is active".to_owned(),
            ));
        }

        let addrs = resolve_and_validate(
            self.resolver.as_ref(),
            sni_host,
            udp_port,
            allow_private_network,
        )
        .await?;

        let tls_config = build_rustls_client_config(&self.roots, &[b"h3"])?;
        let quic_tls = QuicClientConfig::try_from(tls_config)
            .map_err(|err| NetError::Tls(format!("QUIC TLS config error: {err}")))?;
        let mut quinn_cfg = QuinnClientConfig::new(Arc::new(quic_tls));
        let mut transport = TransportConfig::default();
        transport.keep_alive_interval(Some(Duration::from_secs(10)));
        quinn_cfg.transport_config(Arc::new(transport));

        // Dual-stack Happy Eyeballs over up to 4 resolved addresses (50 ms stagger)
        // so an unreachable IPv6 record never stalls an available IPv4 QUIC server.
        let mut join_set = tokio::task::JoinSet::new();
        for (idx, target_addr) in addrs.into_iter().take(4).enumerate() {
            let cfg = quinn_cfg.clone();
            let sni = sni_host.to_owned();
            let tls_timeout = self.timeouts.tls;
            let attempt_cancel = cancel.child_token();
            let delay = Duration::from_millis(50u64.saturating_mul(idx as u64));

            join_set.spawn(async move {
                if !delay.is_zero() {
                    tokio::select! {
                        biased;
                        () = attempt_cancel.cancelled() => return Err(NetError::Cancelled),
                        () = tokio::time::sleep(delay) => {}
                    }
                }
                let bind_addr = match target_addr {
                    SocketAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
                    SocketAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
                };
                let mut endpoint = Endpoint::client(bind_addr)
                    .map_err(|err| NetError::Transport(format!("QUIC UDP bind failed: {err}")))?;
                endpoint.set_default_client_config(cfg);

                let connecting = endpoint.connect(target_addr, &sni).map_err(|err| {
                    NetError::Transport(format!("QUIC connect init failed: {err}"))
                })?;

                tokio::select! {
                    biased;
                    () = attempt_cancel.cancelled() => Err(NetError::Cancelled),
                    res = tokio::time::timeout(tls_timeout, connecting) => {
                        match res {
                            Ok(Ok(conn)) => Ok((endpoint, conn)),
                            Ok(Err(err)) => Err(map_quinn_error(&err)),
                            Err(_) => Err(NetError::Timeout("QUIC handshake timed out".to_owned())),
                        }
                    }
                }
            });
        }

        let mut last_err = None;
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(Ok(pair)) => {
                    join_set.abort_all();
                    return Ok(pair);
                }
                Ok(Err(err)) => {
                    if matches!(err, NetError::Tls(_) | NetError::Cancelled) {
                        join_set.abort_all();
                        return Err(err);
                    }
                    last_err = Some(err);
                }
                Err(join_err) => {
                    last_err = Some(NetError::Transport(format!("QUIC task failed: {join_err}")));
                }
            }
        }

        Err(last_err
            .unwrap_or_else(|| NetError::Dns(format!("no dialable addresses for {sni_host}"))))
    }

    /// Executes a single HTTP/3 request over QUIC (zero automatic redirects).
    ///
    /// Performs single-resolve DNS + SSRF IP validation before sending any UDP
    /// packet. Callers MUST NOT invoke H3 when a TCP proxy is configured.
    ///
    /// Boxed for the same reason as in the driver for HTTP/1.1 and HTTP/2.
    #[allow(clippy::too_many_arguments)]
    pub fn send_once<'a>(
        &'a self,
        method: Method,
        url: &'a Url,
        udp_port: u16,
        headers: &'a BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&'a str>,
        range: Option<(u64, u64)>,
        if_range: Option<&'a str>,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<RawHttpResponse, NetError>> {
        Box::pin(self.exchange(
            method,
            url,
            udp_port,
            headers,
            referrer_url,
            range,
            if_range,
            allow_private_network,
            cancel,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn exchange(
        &self,
        method: Method,
        url: &Url,
        udp_port: u16,
        headers: &BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&str>,
        range: Option<(u64, u64)>,
        if_range: Option<&str>,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> Result<RawHttpResponse, NetError> {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        if url.scheme() != "https" {
            return Err(NetError::Transport(
                "HTTP/3 requires https:// scheme".to_owned(),
            ));
        }

        let host = url
            .host_str()
            .ok_or_else(|| NetError::InvalidUrl("H3 URL missing host".to_owned()))?;
        let sni_host = host.trim_start_matches('[').trim_end_matches(']');

        let (endpoint, quinn_conn) = self
            .connect_quic(sni_host, udp_port, allow_private_network, &cancel)
            .await?;

        let (mut driver, mut send_request) = h3::client::new(h3_quinn::Connection::new(quinn_conn))
            .await
            .map_err(|err| NetError::Transport(format!("H3 session init failed: {err}")))?;

        tokio::spawn(async move {
            let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
        });

        let req = build_h3_request(method, url, headers, referrer_url, range, if_range)?;

        let mut req_stream = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            res = tokio::time::timeout(self.timeouts.ttfb, send_request.send_request(req)) => {
                match res {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(err)) => return Err(NetError::Transport(format!("H3 send_request failed: {err}"))),
                    Err(_) => return Err(NetError::Timeout("H3 send_request timed out".to_owned())),
                }
            }
        };

        req_stream
            .finish()
            .await
            .map_err(|err| NetError::Transport(format!("H3 stream finish failed: {err}")))?;

        let response = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            res = tokio::time::timeout(self.timeouts.ttfb, req_stream.recv_response()) => {
                match res {
                    Ok(Ok(resp)) => resp,
                    Ok(Err(err)) => return Err(NetError::Transport(format!("H3 recv_response failed: {err}"))),
                    Err(_) => return Err(NetError::Timeout("H3 response header (TTFB) timed out".to_owned())),
                }
            }
        };

        let status = response.status();
        let resp_headers = response.headers().clone();
        enforce_response_header_bounds(&resp_headers)?;

        let content_length = resp_headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        let body = Box::new(H3BodyStream {
            stream: req_stream,
            _endpoint: endpoint,
            _send_request: send_request,
            status_code: status.as_u16(),
            content_length,
            idle_timeout: self.timeouts.idle_read,
            cancel,
        });

        Ok(RawHttpResponse {
            status,
            headers: resp_headers,
            protocol: ProtocolKind::H3,
            body,
        })
    }
}

fn build_h3_request(
    method: Method,
    url: &Url,
    headers: &BTreeMap<String, Redacted<String>>,
    referrer_url: Option<&str>,
    range: Option<(u64, u64)>,
    if_range: Option<&str>,
) -> Result<Request<()>, NetError> {
    let uri: http::Uri = url
        .as_str()
        .parse()
        .map_err(|err| NetError::InvalidUrl(format!("invalid H3 URI: {err}")))?;
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(http::header::USER_AGENT, "Downdeck/0.1");

    for (name, val) in headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|err| NetError::InvalidUrl(format!("invalid header name `{name}`: {err}")))?;
        if header_name == http::header::HOST || header_name == http::header::PROXY_AUTHORIZATION {
            continue;
        }
        let header_val = HeaderValue::from_str(val.expose_secret()).map_err(|err| {
            NetError::InvalidUrl(format!("invalid header value for `{name}`: {err}"))
        })?;
        builder = builder.header(header_name, header_val);
    }

    if let Some(page) = referrer_url.and_then(|page| referrer_for(url, page))
        && let Ok(val) = HeaderValue::from_str(&page)
    {
        builder = builder.header(http::header::REFERER, val);
    }
    if let Some((start, end_inclusive)) = range {
        builder = builder.header(
            http::header::RANGE,
            format!("bytes={start}-{end_inclusive}"),
        );
    }
    if let Some(ir) = if_range
        && let Ok(val) = HeaderValue::from_str(ir)
    {
        builder = builder.header(http::header::IF_RANGE, val);
    }

    builder
        .body(())
        .map_err(|err| NetError::InvalidUrl(format!("failed to build H3 request: {err}")))
}

fn map_quinn_error(err: &quinn::ConnectionError) -> NetError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("certificate") || lower.contains("crypto") || lower.contains("tls") {
        return NetError::Tls(msg);
    }
    if matches!(err, quinn::ConnectionError::TimedOut) {
        return NetError::Timeout(msg);
    }
    NetError::Transport(msg)
}

struct H3BodyStream {
    stream: RequestStream<BidiStream<Bytes>, Bytes>,
    _endpoint: Endpoint,
    _send_request: h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>,
    status_code: u16,
    content_length: Option<u64>,
    idle_timeout: Duration,
    cancel: CancellationToken,
}

impl ByteChunkStream for H3BodyStream {
    fn next_chunk(&mut self) -> BoxFuture<'_, Option<Result<Bytes, NetError>>> {
        Box::pin(async move {
            loop {
                if self.cancel.is_cancelled() {
                    return Some(Err(NetError::Cancelled));
                }
                let res = tokio::select! {
                    biased;
                    () = self.cancel.cancelled() => return Some(Err(NetError::Cancelled)),
                    chunk = tokio::time::timeout(self.idle_timeout, self.stream.recv_data()) => {
                        match chunk {
                            Ok(inner) => inner,
                            Err(_) => return Some(Err(NetError::Timeout("H3 idle read timeout".to_owned()))),
                        }
                    }
                };
                match res {
                    Ok(None) => return None,
                    Ok(Some(mut buf)) => {
                        let bytes = buf.copy_to_bytes(buf.remaining());
                        if !bytes.is_empty() {
                            return Some(Ok(bytes));
                        }
                    }
                    Err(err) => {
                        return Some(Err(NetError::Transport(format!(
                            "H3 body read error: {err}"
                        ))));
                    }
                }
            }
        })
    }

    fn negotiated_protocol(&self) -> ProtocolKind {
        ProtocolKind::H3
    }

    fn status_code(&self) -> u16 {
        self.status_code
    }

    fn content_length(&self) -> Option<u64> {
        self.content_length
    }
}
