use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use bytes::Bytes;
use dm_core::error::NetError;
use dm_core::traits::{BoxFuture, ByteChunkStream, DnsResolver};
use dm_platform::NetworkBindingPolicy;
use dm_protocol::Redacted;
use dm_protocol::v1::{ProtocolKind, ProxyScheme, ProxySpec};
use http::header::{HeaderName, HeaderValue};
use http::{HeaderMap, Method, Request, StatusCode, Version};
use http_body_util::{BodyExt as _, Empty, Full};
use hyper::body::Incoming;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::{Client, ResponseFuture};
use hyper_util::rt::TokioExecutor;
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::connector::{
    ConnectorError, SecureRawConnector, TlsRootPolicy, build_rustls_client_config,
    enforce_binding_policy,
};
use crate::headers::enforce_response_header_bounds;
use crate::proxy::proxy_basic_auth_header;
use crate::redirect::referrer_for;
use crate::ssrf::is_own_network;

/// Default time-to-first-byte (response header) timeout (`20 s`).
pub const DEFAULT_TTFB_TIMEOUT: Duration = Duration::from_secs(20);
/// Default idle read-stall timeout between body chunks (`15 s`).
pub const DEFAULT_IDLE_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Raw single-hop HTTP response returned by either `HyperH1H2Driver` or `QuinnH3Driver`.
pub struct RawHttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub protocol: ProtocolKind,
    pub body: Box<dyn ByteChunkStream>,
}

/// Timeouts applied to every network request.
#[derive(Debug, Clone, Copy)]
pub struct NetworkTimeouts {
    pub connect: Duration,
    pub tls: Duration,
    pub ttfb: Duration,
    pub idle_read: Duration,
}

impl Default for NetworkTimeouts {
    fn default() -> Self {
        Self {
            connect: crate::connector::DEFAULT_CONNECT_TIMEOUT,
            tls: crate::connector::DEFAULT_TLS_TIMEOUT,
            ttfb: DEFAULT_TTFB_TIMEOUT,
            idle_read: DEFAULT_IDLE_READ_TIMEOUT,
        }
    }
}

type HttpClient = Client<hyper_rustls::HttpsConnector<SecureRawConnector>, Empty<Bytes>>;

/// Clients are kept, so that their connections are used again.
#[derive(Clone)]
struct Clients {
    public: HttpClient,
    /// May connect to the own network.
    private: HttpClient,
}

impl Clients {
    fn request(&self, req: Request<Empty<Bytes>>, own_network: bool) -> ResponseFuture {
        if own_network {
            self.private.request(req)
        } else {
            self.public.request(req)
        }
    }
}

/// The proxy from the settings, for every request that names none.
#[derive(Clone)]
struct DefaultProxy {
    spec: Arc<ProxySpec>,
    clients: Clients,
}

/// Hyper HTTP/1.1 & HTTP/2 transport driver with warm connection pooling,
/// single-resolve connect-time SSRF enforcement, proxy tunneling, and strict
/// `rustls` (`aws-lc-rs`) TLS verification.
#[derive(Clone)]
pub struct HyperH1H2Driver {
    resolver: Arc<dyn DnsResolver>,
    roots: TlsRootPolicy,
    timeouts: NetworkTimeouts,
    binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
    direct: Clients,
    /// Shared by all clones.
    default_proxy: Arc<RwLock<Option<DefaultProxy>>>,
}

impl HyperH1H2Driver {
    pub fn new(
        resolver: Arc<dyn DnsResolver>,
        roots: TlsRootPolicy,
        timeouts: NetworkTimeouts,
        binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
    ) -> Result<Self, NetError> {
        let direct = build_clients(&resolver, None, &roots, timeouts, &binding_policy)?;
        Ok(Self {
            resolver,
            roots,
            timeouts,
            binding_policy,
            direct,
            default_proxy: Arc::default(),
        })
    }

    /// The proxy for every request that names none. Connections that are open stay as they are.
    pub(crate) fn set_default_proxy(&self, proxy: Option<ProxySpec>) -> Result<(), NetError> {
        let new = proxy.map(|spec| {
            let clients = build_clients(
                &self.resolver,
                Some(&spec),
                &self.roots,
                self.timeouts,
                &self.binding_policy,
            )?;
            let spec = Arc::new(spec);
            Ok(DefaultProxy { spec, clients })
        });
        let new = new.transpose()?;
        let mut slot = self
            .default_proxy
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *slot = new;
        Ok(())
    }

    pub(crate) fn proxy(&self) -> Option<Arc<ProxySpec>> {
        let slot = self
            .default_proxy
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        slot.as_ref().map(|proxy| Arc::clone(&proxy.spec))
    }

    fn default_proxy_for(&self, host: &str) -> Option<DefaultProxy> {
        let slot = self
            .default_proxy
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        slot.clone().filter(|_| !is_own_network(host))
    }

    /// The proxy from the settings, unless `host` is in the own network.
    pub(crate) fn proxy_for(&self, host: &str) -> Option<Arc<ProxySpec>> {
        self.default_proxy_for(host).map(|proxy| proxy.spec)
    }

    /// Connects to `host` for protocols other than HTTP.
    pub(crate) async fn dial(
        &self,
        host: &str,
        port: u16,
        allow_private_network: bool,
    ) -> Result<TcpStream, NetError> {
        let connector = SecureRawConnector::new(
            Arc::clone(&self.resolver),
            self.proxy_for(host).map(|proxy| (*proxy).clone()),
            allow_private_network,
            self.timeouts.connect,
            self.timeouts.tls,
            Arc::clone(&self.binding_policy),
            Arc::new(build_rustls_client_config(&self.roots, &[b"http/1.1"])?),
        );
        connector.dial(host, port).await
    }

    fn enforce_policy(&self) -> Result<(), NetError> {
        let policy = self
            .binding_policy
            .read()
            .map_or_else(|_| NetworkBindingPolicy::default(), |g| g.clone());
        let _ = enforce_binding_policy(&policy)?;
        Ok(())
    }

    /// Executes a single HTTP/1.1 or HTTP/2 request (zero automatic redirects).
    ///
    /// The future is boxed: then this crate compiles the HTTP client once, and not every crate
    /// that awaits a request compiles its own.
    #[allow(clippy::too_many_arguments)]
    pub fn send_once<'a>(
        &'a self,
        method: Method,
        url: &'a Url,
        headers: &'a BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&'a str>,
        range: Option<(u64, u64)>,
        if_range: Option<&'a str>,
        proxy: Option<&'a ProxySpec>,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<RawHttpResponse, NetError>> {
        Box::pin(self.exchange(
            method,
            url,
            headers,
            referrer_url,
            range,
            if_range,
            proxy,
            allow_private_network,
            cancel,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn exchange(
        &self,
        method: Method,
        url: &Url,
        headers: &BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&str>,
        range: Option<(u64, u64)>,
        if_range: Option<&str>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> Result<RawHttpResponse, NetError> {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        // Fail closed before reusing pooled keep-alive sockets if the bound VPN dropped.
        self.enforce_policy()?;

        let default = match proxy {
            Some(_) => None,
            None => self.default_proxy_for(url.host_str().unwrap_or_default()),
        };
        let proxy = proxy.or(default.as_ref().map(|proxy| &*proxy.spec));
        let req = build_http_request(method, url, headers, referrer_url, range, if_range, proxy)?;

        let resp_fut = async {
            if let Some(default) = &default {
                default
                    .clients
                    .request(req, allow_private_network)
                    .await
                    .map_err(|e| map_hyper_client_error(&e))
            } else if let Some(proxy_spec) = proxy {
                let client = build_hyper_client(
                    Arc::clone(&self.resolver),
                    Some(proxy_spec.clone()),
                    allow_private_network,
                    &self.roots,
                    self.timeouts,
                    Arc::clone(&self.binding_policy),
                )?;
                client
                    .request(req)
                    .await
                    .map_err(|e| map_hyper_client_error(&e))
            } else {
                self.direct
                    .request(req, allow_private_network)
                    .await
                    .map_err(|e| map_hyper_client_error(&e))
            }
        };

        let response = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            res = tokio::time::timeout(self.timeouts.ttfb, resp_fut) => {
                match res {
                    Ok(inner) => inner?,
                    Err(_) => return Err(NetError::Timeout("HTTP response header (TTFB) timed out".to_owned())),
                }
            }
        };

        let status = response.status();
        let protocol = match response.version() {
            Version::HTTP_2 => ProtocolKind::H2,
            Version::HTTP_3 => ProtocolKind::H3,
            _ => ProtocolKind::H1,
        };
        let resp_headers = response.headers().clone();
        enforce_response_header_bounds(&resp_headers)?;

        let content_length = resp_headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        let body = Box::new(HyperBodyStream {
            incoming: response.into_body(),
            protocol,
            status_code: status.as_u16(),
            content_length,
            idle_timeout: self.timeouts.idle_read,
            cancel,
        });

        Ok(RawHttpResponse {
            status,
            headers: resp_headers,
            protocol,
            body,
        })
    }

    /// Executes a single HTTP/1.1 or HTTP/2 JSON `POST` request (zero automatic
    /// redirects), reusing [`SecureRawConnector`] (connect-time SSRF + proxy + TLS).
    pub fn send_post_json_once<'a>(
        &'a self,
        url: &'a Url,
        body_json: Bytes,
        headers: &'a BTreeMap<String, Redacted<String>>,
        proxy: Option<&'a ProxySpec>,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<RawHttpResponse, NetError>> {
        Box::pin(self.post(
            url,
            body_json,
            headers,
            proxy,
            allow_private_network,
            cancel,
        ))
    }

    async fn post(
        &self,
        url: &Url,
        body_json: Bytes,
        headers: &BTreeMap<String, Redacted<String>>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        cancel: CancellationToken,
    ) -> Result<RawHttpResponse, NetError> {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        self.enforce_policy()?;

        let default = self.proxy_for(url.host_str().unwrap_or_default());
        let proxy = proxy.or(default.as_deref());
        let uri: http::Uri = url
            .as_str()
            .parse()
            .map_err(|err| NetError::InvalidUrl(format!("invalid URI: {err}")))?;
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(http::header::USER_AGENT, "Downdeck/0.1")
            .header(http::header::CONTENT_TYPE, "application/json");
        for (name, val) in headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
                NetError::InvalidUrl(format!("invalid header name `{name}`: {err}"))
            })?;
            if header_name == http::header::HOST || header_name == http::header::PROXY_AUTHORIZATION
            {
                continue;
            }
            let header_val = HeaderValue::from_str(val.expose_secret()).map_err(|err| {
                NetError::InvalidUrl(format!("invalid header value for `{name}`: {err}"))
            })?;
            builder = builder.header(header_name, header_val);
        }
        if let Some(val) = proxy_authorization(url, proxy) {
            builder = builder.header(http::header::PROXY_AUTHORIZATION, val);
        }
        let req = builder
            .body(Full::new(body_json))
            .map_err(|err| NetError::InvalidUrl(format!("failed to construct POST: {err}")))?;

        let tls_config = build_rustls_client_config(&self.roots, &[])?;
        let proxy_tls_config = Arc::new(build_rustls_client_config(&self.roots, &[b"http/1.1"])?);
        let raw_connector = SecureRawConnector::new(
            Arc::clone(&self.resolver),
            proxy.cloned(),
            allow_private_network,
            self.timeouts.connect,
            self.timeouts.tls,
            Arc::clone(&self.binding_policy),
            proxy_tls_config,
        );
        let https = HttpsConnectorBuilder::new()
            .with_tls_config(tls_config)
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .wrap_connector(raw_connector);
        let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2)
            .build(https);

        let response = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            res = tokio::time::timeout(self.timeouts.ttfb, client.request(req)) => {
                match res {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => return Err(map_hyper_client_error(&e)),
                    Err(_) => return Err(NetError::Timeout("HTTP POST response header (TTFB) timed out".to_owned())),
                }
            }
        };

        let status = response.status();
        let protocol = match response.version() {
            Version::HTTP_2 => ProtocolKind::H2,
            Version::HTTP_3 => ProtocolKind::H3,
            _ => ProtocolKind::H1,
        };
        let resp_headers = response.headers().clone();
        enforce_response_header_bounds(&resp_headers)?;
        let content_length = resp_headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let body = Box::new(HyperBodyStream {
            incoming: response.into_body(),
            protocol,
            status_code: status.as_u16(),
            content_length,
            idle_timeout: self.timeouts.idle_read,
            cancel,
        });

        Ok(RawHttpResponse {
            status,
            headers: resp_headers,
            protocol,
            body,
        })
    }
}

fn build_clients(
    resolver: &Arc<dyn DnsResolver>,
    proxy: Option<&ProxySpec>,
    roots: &TlsRootPolicy,
    timeouts: NetworkTimeouts,
    binding_policy: &Arc<RwLock<NetworkBindingPolicy>>,
) -> Result<Clients, NetError> {
    let build = |own_network| {
        build_hyper_client(
            Arc::clone(resolver),
            proxy.cloned(),
            own_network,
            roots,
            timeouts,
            Arc::clone(binding_policy),
        )
    };
    Ok(Clients {
        public: build(false)?,
        private: build(true)?,
    })
}

fn build_hyper_client(
    resolver: Arc<dyn DnsResolver>,
    proxy: Option<ProxySpec>,
    allow_private_network: bool,
    roots: &TlsRootPolicy,
    timeouts: NetworkTimeouts,
    binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
) -> Result<HttpClient, NetError> {
    // `hyper-rustls` asserts `alpn_protocols` is empty before `.enable_http1().enable_http2()`.
    let tls_config = build_rustls_client_config(roots, &[])?;
    let proxy_tls_config = Arc::new(build_rustls_client_config(roots, &[b"http/1.1"])?);
    let raw_connector = SecureRawConnector::new(
        resolver,
        proxy,
        allow_private_network,
        timeouts.connect,
        timeouts.tls,
        binding_policy,
        proxy_tls_config,
    );

    let https = HttpsConnectorBuilder::new()
        .with_tls_config(tls_config)
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .wrap_connector(raw_connector);

    Ok(Client::builder(TokioExecutor::new())
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(16)
        .build(https))
}

/// The login for an HTTP proxy that gets a plain HTTP request as it is. Any other request goes
/// through a tunnel, and the login only opens it.
fn proxy_authorization(url: &Url, proxy: Option<&ProxySpec>) -> Option<HeaderValue> {
    let proxy =
        proxy.filter(|proxy| matches!(proxy.scheme, ProxyScheme::Http | ProxyScheme::Https))?;
    if url.scheme() != "http" {
        return None;
    }
    HeaderValue::from_str(&proxy_basic_auth_header(proxy)?).ok()
}

/// Builds a sanitized `http::Request<Empty<Bytes>>` for a single hop.
pub(crate) fn build_http_request(
    method: Method,
    url: &Url,
    headers: &BTreeMap<String, Redacted<String>>,
    referrer_url: Option<&str>,
    range: Option<(u64, u64)>,
    if_range: Option<&str>,
    proxy: Option<&ProxySpec>,
) -> Result<Request<Empty<Bytes>>, NetError> {
    let uri: http::Uri = url
        .as_str()
        .parse()
        .map_err(|err| NetError::InvalidUrl(format!("invalid URI: {err}")))?;

    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(http::header::USER_AGENT, "Downdeck/0.1");

    for (name, val) in headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|err| NetError::InvalidUrl(format!("invalid header name `{name}`: {err}")))?;
        // Never allow caller-provided Host or Proxy-Authorization to clobber proxy/origin framing.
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
        let range_val = format!("bytes={start}-{end_inclusive}");
        builder = builder.header(http::header::RANGE, range_val);
    }

    if let Some(ir) = if_range
        && let Ok(val) = HeaderValue::from_str(ir)
    {
        builder = builder.header(http::header::IF_RANGE, val);
    }

    if let Some(val) = proxy_authorization(url, proxy) {
        builder = builder.header(http::header::PROXY_AUTHORIZATION, val);
    }

    builder
        .body(Empty::new())
        .map_err(|err| NetError::InvalidUrl(format!("failed to construct HTTP request: {err}")))
}

fn map_hyper_client_error(err: &hyper_util::client::legacy::Error) -> NetError {
    let mut cur: Option<&(dyn StdError + 'static)> = Some(err);
    let mut saw_tls_text: Option<String> = None;

    while let Some(source) = cur {
        if let Some(conn_err) = source.downcast_ref::<ConnectorError>() {
            return conn_err.0.clone();
        }
        if let Some(tls_err) = source.downcast_ref::<rustls::Error>() {
            return NetError::Tls(tls_err.to_string());
        }
        if let Some(io_err) = source.downcast_ref::<std::io::Error>() {
            if let Some(inner) = io_err.get_ref() {
                if let Some(tls_err) = inner.downcast_ref::<rustls::Error>() {
                    return NetError::Tls(tls_err.to_string());
                }
                if let Some(conn_err) = inner.downcast_ref::<ConnectorError>() {
                    return conn_err.0.clone();
                }
            }
            if io_err.kind() == std::io::ErrorKind::TimedOut {
                return NetError::Timeout(io_err.to_string());
            }
        }
        let text = source.to_string();
        let lower = text.to_ascii_lowercase();
        if saw_tls_text.is_none()
            && (lower.contains("invalid peer certificate")
                || lower.contains("unknownissuer")
                || lower.contains("notvalidforname")
                || lower.contains("certificate")
                || lower.contains("tls")
                || lower.contains("handshake")
                || lower.contains("alert"))
        {
            saw_tls_text = Some(text);
        }
        cur = source.source();
    }

    if let Some(tls_msg) = saw_tls_text {
        return NetError::Tls(tls_msg);
    }
    NetError::Transport(err.to_string())
}

/// Streaming body adapter over `hyper::body::Incoming` enforcing per-chunk idle
/// stall timeout and structured cancellation.
struct HyperBodyStream {
    incoming: Incoming,
    protocol: ProtocolKind,
    status_code: u16,
    content_length: Option<u64>,
    idle_timeout: Duration,
    cancel: CancellationToken,
}

impl ByteChunkStream for HyperBodyStream {
    fn next_chunk(&mut self) -> BoxFuture<'_, Option<Result<Bytes, NetError>>> {
        Box::pin(async move {
            loop {
                if self.cancel.is_cancelled() {
                    return Some(Err(NetError::Cancelled));
                }
                let next_frame = tokio::select! {
                    biased;
                    () = self.cancel.cancelled() => return Some(Err(NetError::Cancelled)),
                    res = tokio::time::timeout(self.idle_timeout, self.incoming.frame()) => {
                        match res {
                            Ok(opt) => opt,
                            Err(_) => return Some(Err(NetError::Timeout("stream idle read timeout".to_owned()))),
                        }
                    }
                };

                match next_frame {
                    None => return None,
                    Some(Err(err)) => {
                        return Some(Err(NetError::Transport(format!(
                            "HTTP body read error: {err}"
                        ))));
                    }
                    Some(Ok(frame)) => {
                        if let Ok(data) = frame.into_data()
                            && !data.is_empty()
                        {
                            return Some(Ok(data));
                        }
                    }
                }
            }
        })
    }

    fn negotiated_protocol(&self) -> ProtocolKind {
        self.protocol
    }

    fn status_code(&self) -> u16 {
        self.status_code
    }

    fn content_length(&self) -> Option<u64> {
        self.content_length
    }
}
