//! The proxy from the settings and the logins of websites.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dm_core::error::NetError;
use dm_core::traits::{BoxFuture, DnsResolver, HttpTransport as _, ProbeRequest};
use dm_net::login::{AuthRequest, SiteLogins};
use dm_net::{SecureHttpTransport, TlsRootPolicy, TransportConfig};
use dm_protocol::Redacted;
use dm_protocol::v1::{Http3Mode, ProxyScheme, ProxySpec};
use rustls_pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

type Seen = Arc<Mutex<Vec<String>>>;

const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// `me:secret`
const PROXY_LOGIN: &str = "Basic bWU6c2VjcmV0";

async fn head_of(stream: &mut (impl AsyncRead + Unpin)) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) => break,
        }
    }
    String::from_utf8(head).unwrap()
}

/// A web server that answers each request with what `answer` makes of its head.
async fn web(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> SocketAddr {
    let listener = TcpListener::bind((HERE, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let answer = Arc::clone(&answer);
            tokio::spawn(async move {
                let head = head_of(&mut stream).await;
                if !head.is_empty() {
                    let _ = stream.write_all(answer(&head).as_bytes()).await;
                }
            });
        }
    });
    address
}

fn ok() -> String {
    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n".to_owned()
}

/// An HTTP proxy that wants a login. It leads every name to `server`.
async fn http_proxy(server: SocketAddr, tls: Option<TlsAcceptor>, seen: Seen) -> SocketAddr {
    async fn serve(mut client: impl AsyncRead + AsyncWrite + Unpin, to: SocketAddr, seen: Seen) {
        let head = head_of(&mut client).await;
        let first = head.lines().next().unwrap_or_default().to_owned();
        if !head
            .to_ascii_lowercase()
            .contains(&format!("proxy-authorization: {PROXY_LOGIN}").to_ascii_lowercase())
        {
            let _ = client
                .write_all(b"HTTP/1.1 407 No\r\nContent-Length: 0\r\n\r\n")
                .await;
            return;
        }
        let mut upstream = TcpStream::connect(to).await.unwrap();
        if first.starts_with("CONNECT ") {
            client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        } else {
            upstream.write_all(head.as_bytes()).await.unwrap();
        }
        seen.lock().unwrap().push(first);
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    }
    let listener = TcpListener::bind((HERE, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let (tls, seen) = (tls.clone(), Arc::clone(&seen));
            tokio::spawn(async move {
                match tls {
                    None => serve(client, server, seen).await,
                    Some(tls) => {
                        if let Ok(client) = tls.accept(client).await {
                            serve(client, server, seen).await;
                        }
                    }
                }
            });
        }
    });
    address
}

/// A SOCKS5 proxy (RFC 1928, RFC 1929) that wants a login. It leads every name to `server`.
async fn socks_proxy(server: SocketAddr, seen: Seen) -> SocketAddr {
    async fn serve(mut client: TcpStream, to: SocketAddr, seen: Seen) -> std::io::Result<()> {
        let mut start = [0; 2];
        client.read_exact(&mut start).await?;
        let mut ways = vec![0; usize::from(start[1])];
        client.read_exact(&mut ways).await?;
        client.write_all(&[5, 2]).await?;
        client.read_u8().await?;
        let mut login = Vec::new();
        for _ in 0..2 {
            let mut text = vec![0; usize::from(client.read_u8().await?)];
            client.read_exact(&mut text).await?;
            login.push(String::from_utf8(text).unwrap());
        }
        let right = login == ["me", "secret"];
        client.write_all(&[1, u8::from(!right)]).await?;
        if !right {
            return Ok(());
        }
        let mut ask = [0; 4];
        client.read_exact(&mut ask).await?;
        let host = match ask[3] {
            1 => Ipv4Addr::from(client.read_u32().await?).to_string(),
            3 => {
                let mut name = vec![0; usize::from(client.read_u8().await?)];
                client.read_exact(&mut name).await?;
                String::from_utf8(name).unwrap()
            }
            kind => panic!("address of kind {kind}"),
        };
        let port = client.read_u16().await?;
        seen.lock().unwrap().push(format!("{host}:{port}"));
        client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        let mut upstream = TcpStream::connect(to).await?;
        tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
        Ok(())
    }
    let listener = TcpListener::bind((HERE, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let _ = serve(client, server, seen).await;
            });
        }
    });
    address
}

/// Knows nothing but `localhost`, and says when it was asked for something else.
struct NoNames(Arc<AtomicUsize>);

impl DnsResolver for NoNames {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        Box::pin(async move {
            if host == "localhost" || host == "127.0.0.1" {
                return Ok(vec![(HERE, port).into()]);
            }
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(NetError::Dns(format!("nobody knows {host}")))
        })
    }
}

fn transport(names: &Arc<AtomicUsize>, tls_roots: TlsRootPolicy) -> SecureHttpTransport {
    let config = TransportConfig {
        tls_roots,
        ..TransportConfig::default()
    };
    SecureHttpTransport::with_resolver(Arc::new(NoNames(Arc::clone(names))), config).unwrap()
}

fn proxy(scheme: ProxyScheme, port: u16, password: &str) -> ProxySpec {
    ProxySpec {
        scheme,
        host: "localhost".to_owned(),
        port,
        username: Some("me".to_owned()),
        password: Some(Redacted::new(password.to_owned())),
    }
}

fn ask(url: &str, own_network: bool) -> ProbeRequest {
    ProbeRequest {
        url: url.to_owned(),
        referrer_url: None,
        headers: BTreeMap::new(),
        proxy: None,
        allow_private_network: own_network,
        http3_mode: Http3Mode::Prefer,
    }
}

async fn talks(mut stream: TcpStream) {
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    assert!(head_of(&mut stream).await.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn everything_public_goes_through_the_proxy_and_nothing_past_it() {
    let hits = Arc::new(AtomicUsize::new(0));
    let server = web({
        let hits = Arc::clone(&hits);
        move |head| {
            hits.fetch_add(1, Ordering::SeqCst);
            assert!(!head.to_ascii_lowercase().contains("me:secret"));
            ok()
        }
    })
    .await;
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(signing_key.serialize_der()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key)
        .unwrap();

    let seen = Seen::default();
    let plain = http_proxy(server, None, Arc::clone(&seen)).await;
    let secure = http_proxy(server, Some(Arc::new(tls).into()), Arc::clone(&seen)).await;
    let socks = socks_proxy(server, Arc::clone(&seen)).await;
    let names = Arc::new(AtomicUsize::new(0));
    let transport = transport(&names, TlsRootPolicy::CustomRoots(vec![cert.der().clone()]));
    // A clone from before sees the proxy, too.
    let job = transport.clone();
    let took = |seen: &Seen| std::mem::take(&mut *seen.lock().unwrap());

    for (scheme, port, http) in [
        (
            ProxyScheme::Http,
            plain.port(),
            "HEAD http://files.example/a HTTP/1.1",
        ),
        (
            ProxyScheme::Https,
            secure.port(),
            "HEAD http://files.example/a HTTP/1.1",
        ),
        (ProxyScheme::Socks5h, socks.port(), "files.example:80"),
    ] {
        transport
            .set_proxy(Some(proxy(scheme, port, "secret")))
            .unwrap();
        let answer = job.probe(ask("http://files.example/a", false)).await;
        assert_eq!(answer.unwrap().total_bytes, Some(5), "{scheme:?}");
        assert_eq!(took(&seen), [http], "{scheme:?}");

        // Other protocols.
        talks(job.dial("files.example", 2121, false).await.unwrap()).await;
        let expected = match scheme {
            ProxyScheme::Socks5h => "files.example:2121",
            _ => "CONNECT files.example:2121 HTTP/1.1",
        };
        assert_eq!(took(&seen), [expected], "{scheme:?}");

        // The own network is not behind it, and still needs permission.
        let near = format!("http://{server}/b");
        assert!(job.probe(ask(&near, true)).await.is_ok());
        assert!(matches!(
            job.probe(ask(&near, false)).await,
            Err(NetError::SsrfBlocked(_))
        ));
        assert!(matches!(
            job.dial("127.0.0.1", server.port(), false).await,
            Err(NetError::SsrfBlocked(_))
        ));
        assert_eq!(took(&seen).len(), 0);

        let wrong = proxy(scheme, port, "guess");
        transport.set_proxy(Some(wrong)).unwrap();
        for failed in [
            job.probe(ask("http://files.example/a", false)).await.err(),
            job.dial("files.example", 2121, false).await.err(),
        ] {
            assert_eq!(failed, Some(NetError::ProxyLogin), "{scheme:?}");
        }
    }

    // Nobody listens there any more.
    let gone = TcpListener::bind((HERE, 0)).await.unwrap();
    let port = gone.local_addr().unwrap().port();
    drop(gone);
    transport
        .set_proxy(Some(proxy(ProxyScheme::Socks5h, port, "secret")))
        .unwrap();
    hits.store(0, Ordering::SeqCst);
    let failed = job
        .probe(ask("http://files.example/a", false))
        .await
        .unwrap_err();
    assert!(failed.is_retryable(), "{failed:?}");
    assert!(failed.to_string().contains("the proxy localhost:"));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(names.load(Ordering::SeqCst), 0, "a name was looked up here");

    transport.set_proxy(None).unwrap();
    let direct = job.probe(ask("http://files.example/a", false)).await;
    assert!(matches!(direct, Err(NetError::Dns(_))));
}

#[derive(Default)]
struct Logins {
    /// The site that has a login, and its header.
    site: String,
    header: &'static str,
    used: Mutex<bool>,
    asked: AtomicUsize,
    refused: AtomicUsize,
}

impl SiteLogins for Logins {
    fn known(&self, request: AuthRequest<'_>) -> Option<Redacted<String>> {
        let known = *self.used.lock().unwrap() && request.site == self.site;
        known.then(|| Redacted::new(self.header.to_owned()))
    }

    fn answer<'a>(
        &'a self,
        request: AuthRequest<'a>,
        challenges: &'a [String],
    ) -> BoxFuture<'a, Option<Redacted<String>>> {
        assert_eq!(challenges, ["Basic realm=\"files\""]);
        assert!(["HEAD", "GET"].contains(&request.method));
        self.asked.fetch_add(1, Ordering::SeqCst);
        *self.used.lock().unwrap() = request.site == self.site;
        Box::pin(async move { self.known(request) })
    }

    fn refused(&self, _: &str) {
        self.refused.fetch_add(1, Ordering::SeqCst);
        *self.used.lock().unwrap() = false;
    }
}

/// Gives out its files to `login` only. `/away` leads to `other`.
fn closed(login: &'static str, other: String, seen: Seen) -> impl Fn(&str) -> String {
    move |head| {
        let sent = head
            .lines()
            .find_map(|line| line.strip_prefix("authorization: "));
        seen.lock().unwrap().push(sent.unwrap_or("-").to_owned());
        let path = head.split(' ').nth(1).unwrap();
        let (status, more) = if path == "/away" {
            ("302 Found", format!("Location: {other}\r\n"))
        } else if path == "/token" {
            ("401 No", "WWW-Authenticate: Bearer\r\n".to_owned())
        } else if sent == Some(login) {
            ("200 OK", String::new())
        } else {
            (
                "401 No",
                "WWW-Authenticate: Basic realm=\"files\"\r\n".to_owned(),
            )
        };
        format!("HTTP/1.1 {status}\r\n{more}Content-Length: 0\r\nConnection: close\r\n\r\n")
    }
}

#[tokio::test]
async fn a_site_gets_its_login_when_it_asks_and_no_other_site_does() {
    let (here, there) = (Seen::default(), Seen::default());
    let second = web(closed("Basic other", String::new(), Arc::clone(&there))).await;
    let away = format!("http://{second}/file");
    let first = web(closed("Basic right", away, Arc::clone(&here))).await;
    let took = |seen: &Seen| std::mem::take(&mut *seen.lock().unwrap());
    let start = |header: &'static str| {
        let transport = SecureHttpTransport::new(TransportConfig::default()).unwrap();
        let logins = Arc::new(Logins {
            site: format!("http://{first}"),
            header,
            ..Logins::default()
        });
        transport.set_logins(logins.clone());
        (transport, logins)
    };

    let (transport, logins) = start("Basic right");
    let file = ask(&format!("http://{first}/file?a=b"), true);
    transport.probe(file.clone()).await.unwrap();
    assert_eq!(took(&here), ["-", "Basic right"]);
    // From now on without the question.
    transport.probe(file.clone()).await.unwrap();
    assert_eq!(took(&here), ["Basic right"]);
    assert_eq!(logins.asked.load(Ordering::SeqCst), 1);

    let away = ask(&format!("http://{first}/away"), true);
    let failed = transport.probe(away).await.unwrap_err();
    let site = format!("http://{second}");
    assert_eq!(failed, NetError::LoginNeeded { site });
    assert!(!failed.is_retryable());
    assert_eq!(took(&there), ["-"]);

    // A login that is no longer right is tried once more after the question, and then given up.
    let (transport, logins) = start("Basic wrong");
    *logins.used.lock().unwrap() = true;
    took(&here);
    let failed = transport.probe(file.clone()).await.unwrap_err();
    assert!(matches!(failed, NetError::LoginNeeded { .. }));
    assert_eq!(took(&here), ["Basic wrong", "Basic wrong"]);
    assert_eq!(logins.refused.load(Ordering::SeqCst), 2);

    // The header of the user goes first, and other questions are not for us.
    let (transport, logins) = start("Basic right");
    let mut own = file;
    let header = Redacted::new("Basic mine".to_owned());
    own.headers.insert("Authorization".to_owned(), header);
    let token = ask(&format!("http://{first}/token"), true);
    for request in [own, token] {
        let failed = transport.probe(request).await.unwrap_err();
        assert_eq!(failed, NetError::AuthExpired { status: 401 });
    }
    assert_eq!(logins.asked.load(Ordering::SeqCst), 0);
}
