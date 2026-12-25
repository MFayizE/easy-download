//! A proxy on this computer for programs that do their own networking, such as `yt-dlp`. It connects
//! them to public addresses only, also after a redirect, and keeps to the chosen network adapter.
//!
//! It passes on `CONNECT` and plain `http://` requests, and reads nothing but the head of a request.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use dm_core::error::NetError;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use url::Url;

use crate::connector::{DEFAULT_CONNECT_TIMEOUT, dial_first_available, enforce_binding_policy};
use crate::dns::resolve_and_validate;
use crate::ssrf::validate_target_host;
use crate::transport::SecureHttpTransport;

/// Some addresses of videos take several kilobytes.
const MAX_HEAD_BYTES: usize = 64 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
/// More connections wait for their turn.
const MAX_CONNECTIONS: usize = 128;

/// Runs until it is dropped, which also ends its connections.
#[derive(Debug)]
pub struct GuardProxy {
    addr: SocketAddr,
    task: JoinHandle<()>,
}

impl GuardProxy {
    /// Listens on a free port that only this computer reaches.
    pub async fn start(transport: SecureHttpTransport) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        Ok(Self {
            addr,
            task: tokio::spawn(accept(listener, transport)),
        })
    }

    /// What a program takes as the address of its proxy.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for GuardProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(listener: TcpListener, transport: SecureHttpTransport) {
    let turns = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    // Dropped together with this task, which ends the connections.
    let mut open = JoinSet::new();
    loop {
        let Ok(turn) = Arc::clone(&turns).acquire_owned().await else {
            return;
        };
        while open.try_join_next().is_some() {}
        match listener.accept().await {
            Ok((client, _)) => {
                let transport = transport.clone();
                open.spawn(async move {
                    let _turn = turn;
                    let _ = serve(client, &transport).await;
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

async fn serve(mut client: TcpStream, transport: &SecureHttpTransport) -> io::Result<()> {
    let _ = client.set_nodelay(true);
    let Ok(head) = tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut client)).await else {
        return Ok(());
    };
    let (head, rest) = head?;
    let Some(request) = Request::parse(&head) else {
        return refuse(&mut client, "400 Bad Request").await;
    };
    let mut server = match dial(transport, &request.host, request.port).await {
        Ok(server) => server,
        Err(NetError::SsrfBlocked(_)) => {
            return refuse(&mut client, "403 Private Network Address").await;
        }
        Err(_) => return refuse(&mut client, "502 Bad Gateway").await,
    };
    let Some(forward) = request.forward else {
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
        server.write_all(&rest).await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
        return Ok(());
    };
    server.write_all(forward.head.as_bytes()).await?;
    // Only the content of this request: what follows may be meant for another server.
    let (from_client, mut to_client) = client.split();
    let (mut from_server, mut to_server) = server.split();
    let mut content = rest
        .as_slice()
        .chain(from_client)
        .take(forward.content_bytes);
    let send = async {
        tokio::io::copy(&mut content, &mut to_server).await?;
        // The server may answer before it has read everything.
        std::future::pending::<io::Result<()>>().await
    };
    tokio::select! {
        failed = send => failed?,
        done = tokio::io::copy(&mut from_server, &mut to_client) => {
            done?;
        }
    }
    to_client.shutdown().await
}

async fn refuse(client: &mut TcpStream, status: &str) -> io::Result<()> {
    let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(answer.as_bytes()).await?;
    client.shutdown().await
}

/// The head of the request with its empty line, and what came after it.
async fn read_head(client: &mut TcpStream) -> io::Result<(String, Vec<u8>)> {
    let mut head = Vec::with_capacity(1024);
    loop {
        let seen = head.len().saturating_sub(3);
        if client.read_buf(&mut head).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if let Some(at) = head[seen..].windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = head.split_off(seen + at + 4);
            let head = String::from_utf8(head).map_err(|_| io::ErrorKind::InvalidData)?;
            return Ok((head, rest));
        }
        if head.len() > MAX_HEAD_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

struct Request {
    host: String,
    port: u16,
    /// What goes to the server. `None` for a tunnel.
    forward: Option<Forward>,
}

struct Forward {
    head: String,
    content_bytes: u64,
}

impl Request {
    fn parse(head: &str) -> Option<Self> {
        let (first, headers) = head.split_once("\r\n")?;
        let mut words = first.split(' ');
        let (method, target, version) = (words.next()?, words.next()?, words.next()?);
        if words.next().is_some() || !version.starts_with("HTTP/1.") {
            return None;
        }
        if method == "CONNECT" {
            // As part of an address, so that every spelling of a host is read as elsewhere.
            let url = Url::parse(&format!("https://{target}")).ok()?;
            if url.path() != "/" || url.username() != "" || url.password().is_some() {
                return None;
            }
            return Some(Self {
                host: url.host_str()?.to_owned(),
                port: url.port_or_known_default()?,
                forward: None,
            });
        }
        // A web page that asks for the address of this proxy sends only a path.
        let url = Url::parse(target).ok().filter(|u| u.scheme() == "http")?;
        let host = url.host_str()?.to_owned();
        let port = url.port_or_known_default()?;
        let authority = url
            .port()
            .map_or_else(|| host.clone(), |port| format!("{host}:{port}"));
        let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
        // One request for each connection: the next one can be for another host.
        let mut forward = format!(
            "{method} {}{query} {version}\r\nHost: {authority}\r\nConnection: close\r\n",
            url.path()
        );
        let mut content_bytes = 0;
        for line in headers.split("\r\n").filter(|line| !line.is_empty()) {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                content_bytes = value.trim().parse().ok()?;
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                return None;
            }
            let own = ["host", "connection", "proxy-connection", "keep-alive"];
            if own.iter().any(|own| name.eq_ignore_ascii_case(own))
                || name.eq_ignore_ascii_case("proxy-authorization")
            {
                continue;
            }
            forward.push_str(line);
            forward.push_str("\r\n");
        }
        forward.push_str("\r\n");
        Some(Self {
            host,
            port,
            forward: Some(Forward {
                head: forward,
                content_bytes,
            }),
        })
    }
}

/// Connects to the address that was checked, so the name cannot lead somewhere else afterwards.
async fn dial(
    transport: &SecureHttpTransport,
    host: &str,
    port: u16,
) -> Result<TcpStream, NetError> {
    validate_target_host(host, false)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs = resolve_and_validate(&*transport.resolver(), host, port, false).await?;
    let adapter = enforce_binding_policy(&transport.network_binding())?;
    dial_first_available(&addrs, adapter.as_ref(), DEFAULT_CONNECT_TIMEOUT).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::transport::TransportConfig;

    #[test]
    fn requests_are_read_and_passed_on_without_the_part_for_the_proxy() {
        let tunnel = Request::parse("CONNECT e.test:443 HTTP/1.1\r\nHost: e.test:443\r\n\r\n");
        let tunnel = tunnel.unwrap();
        assert_eq!((tunnel.host.as_str(), tunnel.port), ("e.test", 443));
        assert!(tunnel.forward.is_none());

        let plain = Request::parse(
            "GET http://e.test:81/a?b=c#d HTTP/1.1\r\nHost: other\r\nAccept: */*\r\n\
             Proxy-Authorization: x\r\nConnection: keep-alive\r\n\r\n",
        )
        .unwrap();
        assert_eq!((plain.host.as_str(), plain.port), ("e.test", 81));
        assert_eq!(
            plain.forward.unwrap().head,
            "GET /a?b=c HTTP/1.1\r\nHost: e.test:81\r\nConnection: close\r\nAccept: */*\r\n\r\n"
        );
        for refused in [
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            "GET https://e.test/ HTTP/1.1\r\n\r\n",
            "GET ftp://e.test/ HTTP/1.1\r\n\r\n",
            "CONNECT e.test:443/x HTTP/1.1\r\n\r\n",
            "CONNECT a@e.test:443 HTTP/1.1\r\n\r\n",
            "GET http://e.test/ HTTP/2 x\r\n\r\n",
            "POST http://e.test/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "\r\n\r\n",
        ] {
            assert!(Request::parse(refused).is_none(), "{refused:?}");
        }
    }

    #[tokio::test]
    async fn private_addresses_are_out_of_reach_in_every_spelling() {
        let inside = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = inside.local_addr().unwrap().port();
        let transport = SecureHttpTransport::new(TransportConfig::default()).unwrap();
        let guard = GuardProxy::start(transport).await.unwrap();
        let ask = async |request: String| {
            let mut client = TcpStream::connect(guard.addr).await.unwrap();
            client.write_all(request.as_bytes()).await.unwrap();
            let mut answer = String::new();
            client.read_to_string(&mut answer).await.unwrap();
            answer
        };
        for host in [
            "127.0.0.1",
            "localhost",
            "2130706433",
            "0x7f.1",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "169.254.169.254",
            "192.168.1.1",
        ] {
            for request in [
                format!("CONNECT {host}:{port} HTTP/1.1\r\n\r\n"),
                format!("GET http://{host}:{port}/ HTTP/1.1\r\n\r\n"),
            ] {
                let answer = ask(request).await;
                assert!(answer.starts_with("HTTP/1.1 403 "), "{host}: {answer}");
            }
        }
        let reached = tokio::time::timeout(Duration::from_millis(100), inside.accept()).await;
        assert!(reached.is_err());
        assert!(
            ask("GET / HTTP/1.1\r\n\r\n".into())
                .await
                .starts_with("HTTP/1.1 400 ")
        );

        let addr = guard.addr;
        drop(guard);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(TcpStream::connect(addr).await.is_err());
    }
}
