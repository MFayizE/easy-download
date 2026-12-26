use std::net::IpAddr;

use dm_core::error::NetError;
use dm_core::traits::DnsResolver;
use dm_protocol::v1::{ProxyScheme, ProxySpec};
use fast_socks5::client::{Config as SocksConfig, Socks5Stream};
use fast_socks5::{AuthenticationMethod, Socks5Command, SocksError, util::target_addr::TargetAddr};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::dns::resolve_and_validate;
use crate::ssrf::validate_ip;

/// Hard maximum size for HTTP proxy `CONNECT` response headers (`16 KiB`).
const MAX_CONNECT_RESPONSE_BYTES: usize = 16 * 1024;

/// Standard RFC 4648 base64 encoder.
#[must_use]
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);

        out.push(char::from(TABLE[((triple >> 18) & 0x3f) as usize]));
        out.push(char::from(TABLE[((triple >> 12) & 0x3f) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(TABLE[((triple >> 6) & 0x3f) as usize]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[(triple & 0x3f) as usize]));
        } else {
            out.push('=');
        }
    }
    out
}

/// Builds the `Basic <base64(user:pass)>` value for `Proxy-Authorization` if
/// credentials are present on `proxy`. Never logged or exposed to origin servers.
pub(crate) fn proxy_basic_auth_header(proxy: &ProxySpec) -> Option<String> {
    let user = proxy.username.as_deref()?;
    let pass = proxy
        .password
        .as_ref()
        .map_or("", |p| p.expose_secret().as_str());
    let raw = format!("{user}:{pass}");
    Some(format!("Basic {}", encode_base64(raw.as_bytes())))
}

/// Establishes an HTTP `CONNECT` tunnel over an already-connected proxy stream.
///
/// Reads response headers strictly up to `\r\n\r\n` without buffering past the
/// header terminator so the subsequent TLS handshake receives every server byte.
pub async fn establish_http_connect_tunnel<S>(
    mut stream: S,
    target_host: &str,
    target_port: u16,
    proxy: &ProxySpec,
) -> Result<S, NetError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if target_host
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\r' || b == b'\n')
    {
        return Err(NetError::InvalidUrl(
            "invalid control characters in CONNECT target host".to_owned(),
        ));
    }

    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };

    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(auth_val) = proxy_basic_auth_header(proxy) {
        req.push_str("Proxy-Authorization: ");
        req.push_str(&auth_val);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|err| NetError::Transport(format!("HTTP CONNECT write failed: {err}")))?;
    stream
        .flush()
        .await
        .map_err(|err| NetError::Transport(format!("HTTP CONNECT flush failed: {err}")))?;

    let mut resp_buf = Vec::with_capacity(256);
    while !resp_buf.ends_with(b"\r\n\r\n") {
        if resp_buf.len() >= MAX_CONNECT_RESPONSE_BYTES {
            return Err(NetError::HeadersTooLarge);
        }
        let mut byte = [0u8; 1];
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|err| NetError::Transport(format!("HTTP CONNECT read failed: {err}")))?;
        if n == 0 {
            return Err(NetError::Transport(
                "HTTP proxy closed connection before CONNECT response completed".to_owned(),
            ));
        }
        resp_buf.push(byte[0]);
    }

    let header_text = String::from_utf8_lossy(&resp_buf);
    let status_line = header_text.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| {
            NetError::Transport(format!(
                "malformed HTTP CONNECT status line: `{status_line}`"
            ))
        })?;

    match status_code {
        200..=299 => Ok(stream),
        407 => Err(NetError::ProxyLogin),
        other => Err(NetError::Transport(format!(
            "HTTP proxy rejected CONNECT with status {other}"
        ))),
    }
}

/// Establishes a SOCKS5 or SOCKS5h TCP tunnel over an already-connected proxy
/// stream using `fast-socks5`.
///
/// - For [`ProxyScheme::Socks5h`]: sends `TargetAddr::Domain` so DNS resolves
///   at the proxy without leaking target hostnames via local DNS.
/// - For [`ProxyScheme::Socks5`]: resolves `target_host` locally once via
///   `resolver`, validates against SSRF, and sends `TargetAddr::Ip`.
pub async fn establish_socks5_tunnel<S>(
    stream: S,
    target_host: &str,
    target_port: u16,
    proxy: &ProxySpec,
    resolver: &dyn DnsResolver,
    allow_private_network: bool,
) -> Result<S, NetError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let auth = proxy.username.as_ref().map(|username| {
        let password = proxy
            .password
            .as_ref()
            .map(|p| p.expose_secret().clone())
            .unwrap_or_default();
        AuthenticationMethod::Password {
            username: username.clone(),
            password,
        }
    });

    let target_host = target_host.trim_start_matches('[').trim_end_matches(']');
    let literal = target_host.parse::<IpAddr>().ok();
    let target_addr = match (proxy.scheme, literal) {
        (ProxyScheme::Socks5 | ProxyScheme::Socks5h, Some(ip)) => {
            validate_ip(ip, allow_private_network)?;
            TargetAddr::Ip((ip, target_port).into())
        }
        (ProxyScheme::Socks5h, None) => TargetAddr::Domain(target_host.to_owned(), target_port),
        (ProxyScheme::Socks5, None) => {
            let addrs =
                resolve_and_validate(resolver, target_host, target_port, allow_private_network)
                    .await?;
            let first = addrs
                .into_iter()
                .next()
                .ok_or_else(|| NetError::Dns(format!("no addresses resolved for {target_host}")))?;
            TargetAddr::Ip(first)
        }
        (ProxyScheme::Http | ProxyScheme::Https, _) => {
            return Err(NetError::Transport(
                "non-SOCKS5 proxy passed to SOCKS5 tunnel builder".to_owned(),
            ));
        }
    };

    let mut socks = Socks5Stream::use_stream(stream, auth, SocksConfig::default())
        .await
        .map_err(|err| match err {
            SocksError::AuthMethodUnacceptable(_) | SocksError::AuthenticationRejected(_) => {
                NetError::ProxyLogin
            }
            err => NetError::Transport(format!("SOCKS5 handshake failed: {err}")),
        })?;

    let _ = socks
        .request(Socks5Command::TCPConnect, target_addr)
        .await
        .map_err(|err| NetError::Transport(format!("SOCKS5 CONNECT failed: {err}")))?;

    Ok(socks.get_socket())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"user:pass"), "dXNlcjpwYXNz");
    }
}
