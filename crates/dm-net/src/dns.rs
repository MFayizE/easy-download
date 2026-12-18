use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use dm_core::error::NetError;
use dm_core::traits::{BoxFuture, DnsResolver};

use crate::ssrf::validate_ip;

/// Default DNS lookup timeout (`10 s`).
pub const DEFAULT_DNS_TIMEOUT: Duration = Duration::from_secs(10);

/// Default OS-backed DNS resolver using `tokio::net::lookup_host`.
#[derive(Debug, Clone, Copy)]
pub struct SystemDnsResolver {
    timeout: Duration,
}

impl Default for SystemDnsResolver {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_DNS_TIMEOUT,
        }
    }
}

impl SystemDnsResolver {
    pub const fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl DnsResolver for SystemDnsResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        let timeout = self.timeout;
        Box::pin(async move {
            let trimmed = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                return Ok(vec![SocketAddr::new(ip, port)]);
            }

            let lookup = tokio::time::timeout(timeout, tokio::net::lookup_host((trimmed, port)))
                .await
                .map_err(|_| NetError::Timeout(format!("DNS lookup timed out for {trimmed}")))?
                .map_err(|err| NetError::Dns(format!("DNS lookup failed for {trimmed}: {err}")))?;

            let addrs: Vec<SocketAddr> = lookup.collect();
            if addrs.is_empty() {
                return Err(NetError::Dns(format!(
                    "DNS returned no addresses for {trimmed}"
                )));
            }
            Ok(addrs)
        })
    }
}

/// Resolves `(host, port)` **once** via `resolver` and validates EVERY returned
/// IP address against SSRF rules before returning dialable `SocketAddr`s.
///
/// Rejecting immediately if any returned IP is blocked prevents dual-record
/// DNS-rebinding attacks and ensures the caller dials the exact validated IP.
pub async fn resolve_and_validate(
    resolver: &dyn DnsResolver,
    host: &str,
    port: u16,
    allow_private_network: bool,
) -> Result<Vec<SocketAddr>, NetError> {
    let addrs = resolver.resolve(host, port).await?;
    if addrs.is_empty() {
        return Err(NetError::Dns(format!(
            "DNS returned no addresses for {host}"
        )));
    }
    for addr in &addrs {
        validate_ip(addr.ip(), allow_private_network)?;
    }
    Ok(addrs)
}

/// Resolves a proxy endpoint `(host, port)` where `127.0.0.1` / `::1` / LAN
/// addresses are explicitly permitted (user-configured local proxy).
pub async fn resolve_proxy_endpoint(
    resolver: &dyn DnsResolver,
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, NetError> {
    let addrs = resolver.resolve(host, port).await?;
    if addrs.is_empty() {
        return Err(NetError::Dns(format!(
            "proxy DNS returned no addresses for {host}"
        )));
    }
    for addr in &addrs {
        validate_ip(addr.ip(), true)?;
    }
    Ok(addrs)
}
