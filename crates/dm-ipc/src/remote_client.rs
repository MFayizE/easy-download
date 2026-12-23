//! Remote HTTPS / WSS transport of [`crate::IpcClient`] (Phase 6, `downdeck --remote`).
//!
//! Everything here is validated **before** a socket is opened: the base URL must be a plain
//! `https://host[:port]` origin, with a base path if the daemon has one, and the bearer token a short run of visible ASCII. The TLS session
//! is established with the single `Arc<rustls::ClientConfig>` of [`crate::remote_tls`], so HTTPS
//! requests and the WSS event stream always agree on the trust policy.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use dm_protocol::Redacted;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use url::{Host, Url};

use crate::base_path::validate_base_path;
use crate::error::IpcError;
use crate::remote_tls::{TlsPolicy, build_client_config};

/// Longest accepted `--remote` URL.
const MAX_URL_BYTES: usize = 2048;
/// Longest accepted bearer token (`ddk_<id8>_<secret43>` is 56 bytes).
const MAX_TOKEN_BYTES: usize = 256;
/// TCP connect budget.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// TLS handshake budget.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Where to dial (resolved by the OS at connect time for names).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Dial {
    Ip(IpAddr),
    Name(String),
}

/// A validated remote endpoint plus its TLS configuration.
#[derive(Clone)]
pub(crate) struct RemoteTarget {
    dial: Dial,
    port: u16,
    /// `host[:port]` exactly as sent in the `Host` header and the WSS authority.
    authority: String,
    /// Precedes every request path: empty, or a valid base path such as `/downdeck`.
    base_path: String,
    server_name: ServerName<'static>,
    tls: Arc<ClientConfig>,
}

impl std::fmt::Debug for RemoteTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTarget")
            .field("authority", &self.authority)
            .finish_non_exhaustive()
    }
}

/// The parts of a validated `--remote` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedBase {
    dial: Dial,
    port: u16,
    authority: String,
    base_path: String,
    server_name: String,
}

fn bad_url(why: &str) -> IpcError {
    IpcError::Protocol(format!("invalid remote URL: {why}"))
}

/// Strict `https://host[:port][/<base path>[/]]` validation (no I/O).
pub(crate) fn parse_base_url(raw: &str) -> Result<ParsedBase, IpcError> {
    if raw.is_empty() {
        return Err(bad_url("it is empty"));
    }
    if raw.len() > MAX_URL_BYTES {
        return Err(bad_url("it is too long"));
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(bad_url("it contains whitespace or control characters"));
    }
    let lower_prefix: String = raw.chars().take(8).collect::<String>().to_ascii_lowercase();
    if !lower_prefix.starts_with("https://") {
        let hint = if lower_prefix.starts_with("http://") {
            "plaintext http:// is refused; use https://"
        } else {
            "the scheme must be https://"
        };
        return Err(bad_url(hint));
    }
    let url = Url::parse(raw).map_err(|_| bad_url("it is not a valid URL"))?;
    if url.scheme() != "https" {
        return Err(bad_url("the scheme must be https://"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad_url(
            "credentials in the URL (user:pass@) are not allowed; give the API key separately",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(bad_url("a query string or fragment is not allowed"));
    }
    let base_path = base_path_of(raw)?;
    let port = url.port_or_known_default().filter(|p| *p != 0);
    let Some(port) = port else {
        return Err(bad_url("the port is invalid"));
    };
    let explicit_port = url.port().filter(|p| *p != 443);
    let (dial, host_text, server_name) = match url.host() {
        Some(Host::Domain(d)) if !d.is_empty() => {
            (Dial::Name(d.to_owned()), d.to_owned(), d.to_owned())
        }
        Some(Host::Ipv4(ip)) => (Dial::Ip(IpAddr::V4(ip)), ip.to_string(), ip.to_string()),
        Some(Host::Ipv6(ip)) => (Dial::Ip(IpAddr::V6(ip)), format!("[{ip}]"), ip.to_string()),
        _ => return Err(bad_url("it has no valid host")),
    };
    let authority = match explicit_port {
        Some(p) => format!("{host_text}:{p}"),
        None => host_text,
    };
    Ok(ParsedBase {
        dial,
        port,
        authority,
        base_path,
        server_name,
    })
}

/// The base path of an `https://` URL, without its final slash. It is read from the text as given,
/// because parsing a URL resolves `..` and turns `\` into `/`.
fn base_path_of(raw: &str) -> Result<String, IpcError> {
    let rest = raw.get("https://".len()..).unwrap_or_default();
    if rest.contains('\\') {
        return Err(bad_url("it contains a backslash"));
    }
    // The URL parser would skip extra slashes and take the first path segment as the host.
    if rest.starts_with('/') {
        return Err(bad_url("it has no valid host"));
    }
    let path = rest.find('/').map_or("", |start| &rest[start..]);
    let base = path.strip_suffix('/').unwrap_or(path);
    if !base.is_empty() {
        validate_base_path(base).map_err(|why| bad_url(&format!("the path {why}")))?;
    }
    Ok(base.to_owned())
}

/// Bearer token shape: 1..=256 bytes of visible ASCII (no whitespace, no control characters).
pub(crate) fn validate_token(token: &Redacted<String>) -> Result<(), IpcError> {
    let t = token.expose_secret();
    // The message never contains the token itself.
    if t.is_empty() {
        return Err(IpcError::Protocol("the remote API key is empty".to_owned()));
    }
    if t.len() > MAX_TOKEN_BYTES {
        return Err(IpcError::Protocol(format!(
            "the remote API key is longer than {MAX_TOKEN_BYTES} bytes"
        )));
    }
    if !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(IpcError::Protocol(
            "the remote API key contains whitespace or control characters".to_owned(),
        ));
    }
    Ok(())
}

impl RemoteTarget {
    /// Validates `base_url` and builds the shared TLS configuration for `policy`.
    pub(crate) fn new(base_url: &str, policy: &TlsPolicy) -> Result<Self, IpcError> {
        let parsed = parse_base_url(base_url)?;
        let server_name = ServerName::try_from(parsed.server_name)
            .map_err(|_| bad_url("the host is not a valid TLS server name"))?;
        Ok(Self {
            dial: parsed.dial,
            port: parsed.port,
            authority: parsed.authority,
            base_path: parsed.base_path,
            server_name,
            tls: build_client_config(policy)?,
        })
    }

    /// `Host` header value.
    pub(crate) fn authority(&self) -> &str {
        &self.authority
    }

    /// Puts the base path in front of an API path.
    pub(crate) fn request_path(&self, path_and_query: &str) -> String {
        format!("{}{path_and_query}", self.base_path)
    }

    /// The event stream's `wss://` URL.
    pub(crate) fn wss_uri(&self, path_and_query: &str) -> String {
        format!("wss://{}{}{path_and_query}", self.authority, self.base_path)
    }

    /// Dials TCP and completes the TLS handshake under the configured verifier.
    pub(crate) async fn connect(&self) -> Result<TlsStream<TcpStream>, IpcError> {
        let dial = async {
            match &self.dial {
                Dial::Ip(ip) => TcpStream::connect((*ip, self.port)).await,
                Dial::Name(name) => TcpStream::connect((name.as_str(), self.port)).await,
            }
        };
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, dial)
            .await
            .map_err(|_| {
                IpcError::Protocol(format!(
                    "remote connection to {} timed out after {}s",
                    self.authority,
                    CONNECT_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| {
                IpcError::Protocol(format!("cannot connect to remote {}: {e}", self.authority))
            })?;
        let _ = tcp.set_nodelay(true);
        let connector = TlsConnector::from(Arc::clone(&self.tls));
        tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            connector.connect(self.server_name.clone(), tcp),
        )
        .await
        .map_err(|_| {
            IpcError::Protocol(format!(
                "TLS handshake with {} timed out after {}s",
                self.authority,
                HANDSHAKE_TIMEOUT.as_secs()
            ))
        })?
        .map_err(|e| {
            IpcError::Protocol(format!(
                "TLS handshake with {} failed: {}",
                self.authority,
                tls_error_text(&e)
            ))
        })
    }
}

/// `tokio-rustls` wraps the rustls error in an `io::Error`; surface the inner message (without
/// rustls' generic "unexpected error:" prefix that `Error::General` carries).
fn tls_error_text(e: &std::io::Error) -> String {
    let text = e
        .get_ref()
        .map_or_else(|| e.to_string(), ToString::to_string);
    text.strip_prefix("unexpected error: ")
        .map_or_else(|| text.clone(), ToOwned::to_owned)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn ok(raw: &str) -> ParsedBase {
        parse_base_url(raw).unwrap_or_else(|e| panic!("{raw}: {e}"))
    }

    #[test]
    fn accepts_plain_https_origins() {
        let a = ok("https://nas.example.com");
        assert_eq!((a.port, a.authority.as_str()), (443, "nas.example.com"));
        assert_eq!(ok("https://nas.example.com/").authority, "nas.example.com");
        assert_eq!(
            ok("HTTPS://NAS.Example.com:8443").authority,
            "nas.example.com:8443"
        );
        assert_eq!(
            ok("https://nas.example.com:443").authority,
            "nas.example.com"
        );
        let v4 = ok("https://127.0.0.1:9443");
        assert_eq!(v4.dial, Dial::Ip("127.0.0.1".parse().unwrap()));
        assert_eq!(v4.authority, "127.0.0.1:9443");
        let v6 = ok("https://[::1]:9443/");
        assert_eq!(v6.dial, Dial::Ip("::1".parse().unwrap()));
        assert_eq!(v6.authority, "[::1]:9443");
    }

    #[test]
    fn refuses_plaintext_and_every_url_shape_that_could_smuggle_something() {
        for bad in [
            "",
            "http://nas.example.com",
            "HTTP://nas.example.com",
            "ftp://nas.example.com",
            "ws://nas.example.com",
            "wss://nas.example.com",
            "nas.example.com",
            "//nas.example.com",
            "https://",
            "https:///",
            "https://user:pass@nas.example.com",
            "https://user@nas.example.com",
            "https://:pass@nas.example.com",
            "https://nas.example.com/v1",
            "https://nas.example.com/v1/health",
            "https://nas.example.com//",
            "https://nas.example.com/downdeck//",
            "https://nas.example.com//downdeck",
            "https://nas.example.com/a//b",
            "https://nas.example.com/a/../downdeck",
            "https://nas.example.com/downdeck/..",
            "https://nas.example.com/./downdeck",
            "https://nas.example.com/%64owndeck",
            "https://nas.example.com/ez%2fdl",
            "https://nas.example.com/downdeck?x=1",
            "https://nas.example.com/downdeck?",
            "https://nas.example.com/downdeck#f",
            "https://nas.example.com\\downdeck",
            "https://nas.example.com/a\\..\\b",
            "https://user@nas.example.com/downdeck",
            "https:///nas.example.com/downdeck",
            "http://nas.example.com/downdeck",
            "https://nas.example.com?x=1",
            "https://nas.example.com/?",
            "https://nas.example.com/#",
            "https://nas.example.com/#frag",
            "https://nas.example.com:0",
            "https://nas.example.com:99999",
            "https://nas.example.com:abc",
            "https://na s.example.com",
            "https://nas.example.com\n",
            "https://nas.example.com\r\nHost: evil",
            "https://nas.example.com\t",
            "https://nas.exam\0ple.com",
            " https://nas.example.com",
            "https://nas.example.com ",
            "https://exa mple.com",
        ] {
            assert!(parse_base_url(bad).is_err(), "must refuse {bad:?}");
        }
        let long = format!("https://{}.example.com", "a".repeat(MAX_URL_BYTES));
        assert!(parse_base_url(&long).is_err());
    }

    #[test]
    fn accepts_a_base_path_and_ignores_one_final_slash() {
        for (raw, base) in [
            ("https://nas.example.com", ""),
            ("https://nas.example.com/", ""),
            ("https://nas.example.com/downdeck", "/downdeck"),
            ("https://nas.example.com:8443/downdeck/", "/downdeck"),
            ("https://[::1]:8443/apps/downdeck", "/apps/downdeck"),
        ] {
            assert_eq!(ok(raw).base_path, base, "{raw}");
        }
    }

    #[test]
    fn http_refusal_message_is_actionable() {
        let e = parse_base_url("http://nas.example.com")
            .unwrap_err()
            .to_string();
        assert!(e.contains("plaintext http:// is refused"), "{e}");
    }

    #[test]
    fn token_shape_is_validated_without_echoing_it() {
        let tok = |s: &str| Redacted::new(s.to_owned());
        assert!(validate_token(&tok("ddk_abcd1234_Zm9vYmFyYmF6")).is_ok());
        for bad in [
            "",
            "has space",
            "tab\there",
            "new\nline",
            "nul\0byte",
            "caf\u{e9}",
        ] {
            let err = validate_token(&tok(bad)).unwrap_err().to_string();
            assert!(!err.contains(bad) || bad.is_empty(), "{err}");
        }
        assert!(validate_token(&tok(&"a".repeat(256))).is_ok());
        assert!(validate_token(&tok(&"a".repeat(257))).is_err());
    }
}
