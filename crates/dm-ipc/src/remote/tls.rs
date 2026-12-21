//! TLS / plaintext TCP listener for the remote transport.
//!
//! * `rustls 0.23.49` + `aws-lc-rs` only (no `ring`), TLS 1.3 and 1.2, ALPN `h2`, `http/1.1`.
//! * `10 s` handshake timeout; at most [`MAX_CONNECTIONS`] live connections and
//!   [`MAX_CONNECTIONS_PER_IP`] per client IP (trusted-proxy peers are exempt from the per-IP cap).
//! * Excess connections are dropped immediately instead of queued, so a flood cannot starve
//!   `accept` for legitimate clients on other addresses.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use rustls::ServerConfig;
use rustls_pki_types::pem::PemObject as _;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use super::cidr::Cidr;

/// Live connection cap.
pub const MAX_CONNECTIONS: usize = 256;
/// Live connections allowed per client IP.
pub const MAX_CONNECTIONS_PER_IP: u32 = 64;
/// TLS handshake deadline.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Parses PEM certificate chain + private key into a rustls server config.
pub fn load_server_config(cert_pem: &[u8], key_pem: &[u8]) -> Result<Arc<ServerConfig>, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("invalid certificate PEM: {e}"))?;
    if certs.is_empty() {
        return Err("certificate PEM contains no certificate".to_owned());
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem)
        .map_err(|e| format!("invalid private key PEM: {e}"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| format!("TLS protocol setup failed: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("certificate/key rejected: {e}"))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// Plain or TLS byte stream.
pub enum MaybeTls {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for MaybeTls {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MaybeTls {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

type IpCounts = Arc<Mutex<HashMap<IpAddr, u32>>>;

/// Releases the global permit and the per-IP count when the connection closes.
struct ConnGuard {
    _permit: OwnedSemaphorePermit,
    counted: Option<(IpAddr, IpCounts)>,
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        if let Some((ip, counts)) = self.counted.take()
            && let Ok(mut map) = counts.lock()
            && let Some(n) = map.get_mut(&ip)
        {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(&ip);
            }
        }
    }
}

/// An accepted connection that keeps its limits reserved until dropped.
pub struct GuardedIo {
    inner: MaybeTls,
    _guard: ConnGuard,
}

impl AsyncRead for GuardedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for GuardedIo {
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

/// `axum::serve::Listener` over TCP (plain, or TLS when a config was supplied).
pub struct RemoteListener {
    rx: mpsc::Receiver<(GuardedIo, SocketAddr)>,
    local: SocketAddr,
}

impl RemoteListener {
    /// Address the listener is bound to (useful with port `0`).
    #[must_use]
    pub const fn bound_addr(&self) -> SocketAddr {
        self.local
    }

    /// Binds `addr` and starts the accept loop (it ends when the listener is dropped).
    pub async fn bind(
        addr: SocketAddr,
        tls: Option<Arc<ServerConfig>>,
        trusted_proxies: Vec<Cidr>,
    ) -> io::Result<Self> {
        let tcp = TcpListener::bind(addr).await?;
        let local = tcp.local_addr()?;
        let (tx, rx) = mpsc::channel(64);
        let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let counts: IpCounts = Arc::new(Mutex::new(HashMap::new()));
        let acceptor = tls.map(TlsAcceptor::from);
        tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    biased;
                    () = tx.closed() => break,
                    res = tcp.accept() => res,
                };
                let Ok((sock, peer)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    drop(sock);
                    continue;
                };
                // Disable Nagle: small HTTP/1.1 responses and WebSocket frames must not wait for a
                // delayed ACK. Best effort - a failure is harmless.
                let _ = sock.set_nodelay(true);
                let ip = peer.ip();
                let exempt = trusted_proxies.iter().any(|c| c.contains(ip));
                let counted = if exempt {
                    None
                } else {
                    let Ok(mut map) = counts.lock() else {
                        drop(sock);
                        continue;
                    };
                    let n = map.entry(ip).or_insert(0);
                    if *n >= MAX_CONNECTIONS_PER_IP {
                        drop(sock);
                        continue;
                    }
                    *n += 1;
                    Some((ip, Arc::clone(&counts)))
                };
                let guard = ConnGuard {
                    _permit: permit,
                    counted,
                };
                let tx = tx.clone();
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let io = match acceptor {
                        Some(acc) => {
                            match tokio::time::timeout(HANDSHAKE_TIMEOUT, acc.accept(sock)).await {
                                Ok(Ok(tls)) => MaybeTls::Tls(Box::new(tls)),
                                _ => return,
                            }
                        }
                        None => MaybeTls::Plain(sock),
                    };
                    let _ = tx
                        .send((
                            GuardedIo {
                                inner: io,
                                _guard: guard,
                            },
                            peer,
                        ))
                        .await;
                });
            }
        });
        Ok(Self { rx, local })
    }
}

/// TCP peer address of an accepted remote connection (used via `ConnectInfo<PeerAddr>`).
#[derive(Debug, Clone, Copy)]
pub struct PeerAddr(pub SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, RemoteListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, RemoteListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

impl axum::serve::Listener for RemoteListener {
    type Io = GuardedIo;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if let Some(v) = self.rx.recv().await {
                return v;
            }
            std::future::pending::<()>().await;
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local)
    }
}
