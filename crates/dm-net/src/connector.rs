use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use dm_core::error::NetError;
use dm_core::traits::DnsResolver;
use dm_platform::{NetworkBindingPolicy, NetworkInterface};
use dm_protocol::v1::{ProxyScheme, ProxySpec};
use http::Uri;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::TokioIo;
use rustls::client::ClientConfig;
use rustls_pki_types::{CertificateDer, ServerName};
use rustls_platform_verifier::BuilderVerifierExt as _;
use socket2::{Domain, Protocol, Socket, TcpKeepalive, Type};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tower_service::Service;

use crate::dns::{resolve_and_validate, resolve_proxy_endpoint};
use crate::proxy::{establish_http_connect_tunnel, establish_socks5_tunnel};
use crate::ssrf::validate_target_host;

/// Default TCP connect timeout (`10 s`).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default TLS / QUIC handshake timeout (`10 s`).
pub const DEFAULT_TLS_TIMEOUT: Duration = Duration::from_secs(10);

/// Root trust configuration for TLS verification.
///
/// Production builds ALWAYS use [`TlsRootPolicy::PlatformVerifier`] backed by
/// `rustls-platform-verifier` + `aws-lc-rs`. [`TlsRootPolicy::CustomRoots`]
/// still performs full WebPKI chain, signature, expiry, and hostname
/// verification against caller-provided trust anchors (used for deterministic
/// local mock-server CA tests); certificate skipping is never supported.
#[derive(Debug, Clone, Default)]
pub enum TlsRootPolicy {
    #[default]
    PlatformVerifier,
    CustomRoots(Vec<CertificateDer<'static>>),
}

/// Builds a strict TLS 1.2/1.3 `rustls::ClientConfig` explicitly using
/// `aws-lc-rs` (never `ring`, never uninitialized global provider, never
/// cert-skipping).
pub fn build_rustls_client_config(
    roots: &TlsRootPolicy,
    alpn_protocols: &[&[u8]],
) -> Result<ClientConfig, NetError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| NetError::Tls(format!("TLS protocol version config failed: {err}")))?;

    let mut config = match roots {
        TlsRootPolicy::PlatformVerifier => builder
            .with_platform_verifier()
            .map_err(|err| NetError::Tls(format!("platform TLS verifier init failed: {err}")))?
            .with_no_client_auth(),
        TlsRootPolicy::CustomRoots(certs) => {
            let mut store = rustls::RootCertStore::empty();
            for cert in certs {
                store
                    .add(cert.clone())
                    .map_err(|err| NetError::Tls(format!("invalid custom root cert: {err}")))?;
            }
            builder.with_root_certificates(store).with_no_client_auth()
        }
    };

    config.alpn_protocols = alpn_protocols.iter().map(|p| (*p).to_vec()).collect();
    Ok(config)
}

/// Opens a `socket2`-tuned non-blocking TCP connection to a single pre-validated
/// [`SocketAddr`] (`TCP_NODELAY = true`, TCP keepalive `30 s` / `10 s`, cross-platform
/// NIC-binding hook).
pub async fn dial_tcp_tuned(
    addr: SocketAddr,
    nic: Option<&NetworkInterface>,
    connect_timeout: Duration,
) -> Result<TcpStream, NetError> {
    let domain = match addr {
        SocketAddr::V4(_) => Domain::IPV4,
        SocketAddr::V6(_) => Domain::IPV6,
    };
    let sock = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))
        .map_err(|err| NetError::Transport(format!("socket create failed: {err}")))?;
    sock.set_nonblocking(true)
        .map_err(|err| NetError::Transport(format!("set_nonblocking failed: {err}")))?;
    sock.set_tcp_nodelay(true)
        .map_err(|err| NetError::Transport(format!("set_tcp_nodelay failed: {err}")))?;

    if let Some(interface) = nic {
        if let Some(bind_addr) = dm_platform::local_bind_addr(interface, addr.is_ipv6())
            .map_err(|err| NetError::Transport(err.to_string()))?
        {
            sock.bind(&bind_addr.into())
                .map_err(|err| NetError::Transport(format!("local IP bind failed: {err}")))?;
        } else {
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawSocket as _;
                dm_platform::bind_raw_socket_to_interface(
                    sock.as_raw_socket(),
                    addr.is_ipv6(),
                    interface,
                )
                .map_err(|err| NetError::Transport(err.to_string()))?;
            }
            #[cfg(unix)]
            {
                use std::os::unix::io::AsRawFd as _;
                dm_platform::bind_raw_socket_to_interface(
                    sock.as_raw_fd(),
                    addr.is_ipv6(),
                    interface,
                )
                .map_err(|err| NetError::Transport(err.to_string()))?;
            }
        }
    }

    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(30))
        .with_interval(Duration::from_secs(10));
    let _ = sock.set_tcp_keepalive(&keepalive);

    let std_sock: std::net::TcpStream = sock.into();
    let tokio_sock = TcpSocket::from_std_stream(std_sock);

    tokio::time::timeout(connect_timeout, tokio_sock.connect(addr))
        .await
        .map_err(|_| NetError::Timeout(format!("TCP connect timed out to {addr}")))?
        .map_err(|err| NetError::Transport(format!("TCP connect failed to {addr}: {err}")))
}

/// Evaluates the active [`NetworkBindingPolicy`] fail-closed before dialing.
pub fn enforce_binding_policy(
    policy: &NetworkBindingPolicy,
) -> Result<Option<NetworkInterface>, NetError> {
    if policy.vpn_kill_switch
        && let Err(err) = policy.check_kill_switch()
    {
        return Err(NetError::VpnKillSwitchTriggered(err.to_string()));
    }
    Ok(policy.bind_interface.clone())
}

/// Dials the first reachable address in `addrs` sequentially using `dial_tcp_tuned`.
///
/// `addrs` must already be SSRF-validated (see `resolve_and_validate`); dual-stack hosts fall
/// back to the next validated address when the first one is unreachable (e.g. no IPv6 route).
pub async fn dial_first_available(
    addrs: &[SocketAddr],
    nic: Option<&NetworkInterface>,
    connect_timeout: Duration,
) -> Result<TcpStream, NetError> {
    let mut last_err = None;
    for &addr in addrs {
        match dial_tcp_tuned(addr, nic, connect_timeout).await {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| NetError::Transport("no dialable socket addresses".to_owned())))
}

/// Underlying stream returned by [`SecureRawConnector`] to `hyper-rustls`.
#[derive(Debug)]
pub enum RawTransportStream {
    Plain(TcpStream),
    HttpsProxy(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for RawTransportStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::HttpsProxy(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for RawTransportStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::HttpsProxy(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::HttpsProxy(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::HttpsProxy(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Wrapper implementing `hyper_util::client::legacy::connect::Connection` so
/// `hyper` knows whether a plain HTTP connection is speaking directly to an
/// HTTP proxy (absolute-URI form) vs tunneled/direct.
#[derive(Debug)]
pub struct SecureIo {
    inner: TokioIo<RawTransportStream>,
    is_http_proxy: bool,
}

impl Connection for SecureIo {
    fn connected(&self) -> Connected {
        let conn = Connected::new();
        if self.is_http_proxy {
            conn.proxy(true)
        } else {
            conn
        }
    }
}

impl hyper::rt::Read for SecureIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: hyper::rt::ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl hyper::rt::Write for SecureIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Error wrapper carrying typed [`NetError`] across `hyper_util` connector boundary.
#[derive(Debug)]
pub struct ConnectorError(pub NetError);

impl std::fmt::Display for ConnectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ConnectorError {}

/// Single-resolve SSRF-enforcing TCP & proxy tunnel connector wrapped by `hyper-rustls`.
#[derive(Clone)]
pub struct SecureRawConnector {
    resolver: Arc<dyn DnsResolver>,
    proxy: Option<ProxySpec>,
    allow_private_network: bool,
    connect_timeout: Duration,
    tls_timeout: Duration,
    binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
    proxy_tls_config: Arc<ClientConfig>,
}

impl SecureRawConnector {
    pub fn new(
        resolver: Arc<dyn DnsResolver>,
        proxy: Option<ProxySpec>,
        allow_private_network: bool,
        connect_timeout: Duration,
        tls_timeout: Duration,
        binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
        proxy_tls_config: Arc<ClientConfig>,
    ) -> Self {
        Self {
            resolver,
            proxy,
            allow_private_network,
            connect_timeout,
            tls_timeout,
            binding_policy,
            proxy_tls_config,
        }
    }

    /// For [`Self::dial`] with fixed rules.
    pub fn with_rules(
        resolver: Arc<dyn DnsResolver>,
        proxy: Option<ProxySpec>,
        allow_private_network: bool,
        connect_timeout: Duration,
        binding: NetworkBindingPolicy,
        roots: &TlsRootPolicy,
    ) -> Result<Self, NetError> {
        Ok(Self::new(
            resolver,
            proxy,
            allow_private_network,
            connect_timeout,
            DEFAULT_TLS_TIMEOUT,
            Arc::new(RwLock::new(binding)),
            Arc::new(build_rustls_client_config(roots, &[b"http/1.1"])?),
        ))
    }

    fn current_nic_checked(&self) -> Result<Option<NetworkInterface>, NetError> {
        let policy = self
            .binding_policy
            .read()
            .map_or_else(|_| NetworkBindingPolicy::default(), |g| g.clone());
        enforce_binding_policy(&policy)
    }

    /// Connects to a server for something that is not HTTP: by the same rules, and through the
    /// same proxy. Everything goes through the tunnel as it is.
    pub async fn dial(&self, host: &str, port: u16) -> Result<TcpStream, NetError> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let io = self.open(host, port, true).await.map_err(|err| err.0)?;
        match io.inner.into_inner() {
            RawTransportStream::Plain(tcp) => Ok(tcp),
            RawTransportStream::HttpsProxy(tls) => bridge(*tls).await,
        }
    }

    async fn connect_uri(self, uri: Uri) -> Result<SecureIo, ConnectorError> {
        let scheme = uri.scheme_str().unwrap_or("http");
        let is_https = scheme.eq_ignore_ascii_case("https");
        let host = uri
            .host()
            .ok_or_else(|| ConnectorError(NetError::InvalidUrl("URI missing host".to_owned())))?;
        let port = uri.port_u16().unwrap_or(if is_https { 443 } else { 80 });
        self.open(host, port, is_https).await
    }

    /// `tunnel` is `false` for plain HTTP only: an HTTP proxy takes such requests as they are.
    async fn open(&self, host: &str, port: u16, tunnel: bool) -> Result<SecureIo, ConnectorError> {
        validate_target_host(host, self.allow_private_network).map_err(ConnectorError)?;
        let active_nic = self.current_nic_checked().map_err(ConnectorError)?;

        match self.proxy {
            None => {
                // Direct Mode: resolve host ONCE via DnsResolver, validate every returned IP,
                // and dial that exact SocketAddr (eliminates DNS-rebinding TOCTOU).
                let addrs = resolve_and_validate(
                    self.resolver.as_ref(),
                    host,
                    port,
                    self.allow_private_network,
                )
                .await
                .map_err(ConnectorError)?;
                let tcp = dial_first_available(&addrs, active_nic.as_ref(), self.connect_timeout)
                    .await
                    .map_err(ConnectorError)?;
                Ok(SecureIo {
                    inner: TokioIo::new(RawTransportStream::Plain(tcp)),
                    is_http_proxy: false,
                })
            }
            Some(ref proxy) => {
                self.connect_via_proxy(proxy, host, port, tunnel, active_nic.as_ref())
                    .await
            }
        }
    }

    async fn connect_via_proxy(
        &self,
        proxy: &ProxySpec,
        target_host: &str,
        target_port: u16,
        tunnel: bool,
        active_nic: Option<&NetworkInterface>,
    ) -> Result<SecureIo, ConnectorError> {
        let late = |step: &str| ConnectorError(NetError::Timeout(step.to_owned()));
        // Says that it is the proxy that is missing, and not the server.
        let missing = |err: NetError| {
            ConnectorError(match err {
                NetError::Dns(_) | NetError::Timeout(_) | NetError::Transport(_) => {
                    let ProxySpec { host, port, .. } = proxy;
                    NetError::Transport(format!("the proxy {host}:{port} does not answer"))
                }
                other => other,
            })
        };
        let proxy_addrs = resolve_proxy_endpoint(self.resolver.as_ref(), &proxy.host, proxy.port)
            .await
            .map_err(missing)?;
        let tcp = dial_first_available(&proxy_addrs, active_nic, self.connect_timeout)
            .await
            .map_err(missing)?;

        match proxy.scheme {
            ProxyScheme::Socks5 | ProxyScheme::Socks5h => {
                let tunneled = tokio::time::timeout(
                    self.connect_timeout,
                    establish_socks5_tunnel(
                        tcp,
                        target_host,
                        target_port,
                        proxy,
                        self.resolver.as_ref(),
                        self.allow_private_network,
                    ),
                )
                .await
                .map_err(|_| late("SOCKS5 connect timeout"))?
                .map_err(ConnectorError)?;
                Ok(SecureIo {
                    inner: TokioIo::new(RawTransportStream::Plain(tunneled)),
                    is_http_proxy: false,
                })
            }
            ProxyScheme::Http => {
                if tunnel {
                    let tunneled = tokio::time::timeout(
                        self.connect_timeout,
                        establish_http_connect_tunnel(tcp, target_host, target_port, proxy),
                    )
                    .await
                    .map_err(|_| late("HTTP CONNECT timeout"))?
                    .map_err(ConnectorError)?;
                    Ok(SecureIo {
                        inner: TokioIo::new(RawTransportStream::Plain(tunneled)),
                        is_http_proxy: false,
                    })
                } else {
                    // Plain HTTP over HTTP proxy uses standard absolute-URI proxy framing.
                    Ok(SecureIo {
                        inner: TokioIo::new(RawTransportStream::Plain(tcp)),
                        is_http_proxy: true,
                    })
                }
            }
            ProxyScheme::Https => {
                let server_name = ServerName::try_from(proxy.host.clone()).map_err(|_| {
                    ConnectorError(NetError::InvalidUrl(format!(
                        "invalid HTTPS proxy server name `{}`",
                        proxy.host
                    )))
                })?;
                let tls = TlsConnector::from(Arc::clone(&self.proxy_tls_config));
                let proxy_tls =
                    tokio::time::timeout(self.tls_timeout, tls.connect(server_name, tcp))
                        .await
                        .map_err(|_| late("HTTPS proxy TLS timeout"))?
                        .map_err(|err| {
                            ConnectorError(NetError::Tls(format!(
                                "HTTPS proxy TLS handshake failed: {err}"
                            )))
                        })?;

                if tunnel {
                    let tunneled = tokio::time::timeout(
                        self.connect_timeout,
                        establish_http_connect_tunnel(proxy_tls, target_host, target_port, proxy),
                    )
                    .await
                    .map_err(|_| late("HTTPS proxy CONNECT timeout"))?
                    .map_err(ConnectorError)?;
                    Ok(SecureIo {
                        inner: TokioIo::new(RawTransportStream::HttpsProxy(Box::new(tunneled))),
                        is_http_proxy: false,
                    })
                } else {
                    Ok(SecureIo {
                        inner: TokioIo::new(RawTransportStream::HttpsProxy(Box::new(proxy_tls))),
                        is_http_proxy: true,
                    })
                }
            }
        }
    }
}

/// Some libraries take nothing but a TCP connection. This is one on this computer that leads into
/// the encrypted connection to a proxy.
async fn bridge(mut proxy: TlsStream<TcpStream>) -> Result<TcpStream, NetError> {
    let pair = async {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let near = TcpStream::connect(listener.local_addr()?).await?;
        loop {
            let (far, from) = listener.accept().await?;
            // Another program could have been faster.
            if from == near.local_addr()? {
                return Ok((near, far));
            }
        }
    };
    let (near, mut far) = pair
        .await
        .map_err(|err: io::Error| NetError::Transport(format!("local connection failed: {err}")))?;
    let _ = near.set_nodelay(true);
    let _ = far.set_nodelay(true);
    tokio::spawn(async move {
        let _ = tokio::io::copy_bidirectional(&mut far, &mut proxy).await;
    });
    Ok(near)
}

impl Service<Uri> for SecureRawConnector {
    type Response = SecureIo;
    type Error = ConnectorError;
    type Future =
        Pin<Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Uri) -> Self::Future {
        let this = self.clone();
        Box::pin(this.connect_uri(req))
    }
}
