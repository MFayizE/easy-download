use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use dm_core::error::NetError;
use dm_core::traits::{BoxFuture, DnsResolver};
use hickory_resolver::Resolver;
use hickory_resolver::config::{NameServerConfig, ResolverConfig, ResolverOpts};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use url::Url;

use crate::ssrf::validate_ip;

/// Default DNS lookup timeout (`10 s`).
pub const DEFAULT_DNS_TIMEOUT: Duration = Duration::from_secs(10);

/// Built-in Cloudflare DoH preset (`ADR-026`).
pub const CLOUDFLARE_DOH_ENDPOINT: &str = "https://cloudflare-dns.com/dns-query";
pub const CLOUDFLARE_BOOTSTRAP_IPS: &[IpAddr] = &[
    IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
    IpAddr::V4(Ipv4Addr::new(1, 0, 0, 1)),
];

/// Built-in Quad9 DoH preset (`ADR-026`).
pub const QUAD9_DOH_ENDPOINT: &str = "https://dns.quad9.net/dns-query";
pub const QUAD9_BOOTSTRAP_IPS: &[IpAddr] = &[
    IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)),
    IpAddr::V4(Ipv4Addr::new(149, 112, 112, 112)),
];

/// Active DNS resolution mode (`System` default or HTTPS `DoH`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DnsMode {
    #[default]
    System,
    Doh {
        endpoint: String,
        bootstrap_ips: Vec<IpAddr>,
    },
}

impl DnsMode {
    /// Returns the Cloudflare DoH preset configuration.
    pub fn cloudflare() -> Self {
        Self::Doh {
            endpoint: CLOUDFLARE_DOH_ENDPOINT.to_owned(),
            bootstrap_ips: CLOUDFLARE_BOOTSTRAP_IPS.to_vec(),
        }
    }

    /// Returns the Quad9 DoH preset configuration.
    pub fn quad9() -> Self {
        Self::Doh {
            endpoint: QUAD9_DOH_ENDPOINT.to_owned(),
            bootstrap_ips: QUAD9_BOOTSTRAP_IPS.to_vec(),
        }
    }
}

/// Validates a DoH endpoint URL and its IP-literal bootstrap addresses.
///
/// Rejects plaintext `http://`, missing host, embedded credentials, and empty
/// `bootstrap_ips` so DoH never relies on recursive plaintext system DNS to
/// bootstrap itself.
pub fn validate_doh_config(
    endpoint: &str,
    bootstrap_ips: &[IpAddr],
) -> Result<(String, String), NetError> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(NetError::InvalidUrl(
            "DoH endpoint must be a non-empty https:// URL".to_owned(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|e| NetError::InvalidUrl(format!("invalid DoH endpoint URL: {e}")))?;
    if parsed.scheme() != "https" {
        return Err(NetError::InvalidUrl(
            "DoH endpoint MUST use https:// (plaintext http:// DoH is rejected)".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(NetError::InvalidUrl(
            "DoH endpoint must not embed credentials".to_owned(),
        ));
    }
    let server_name = parsed
        .host_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::InvalidUrl("DoH endpoint missing host".to_owned()))?
        .to_owned();
    if bootstrap_ips.is_empty() {
        return Err(NetError::InvalidUrl(
            "DoH configuration requires at least one explicit bootstrap IP address".to_owned(),
        ));
    }
    let path = if parsed.path().is_empty() || parsed.path() == "/" {
        "/dns-query".to_owned()
    } else {
        parsed.path().to_owned()
    };
    Ok((server_name, path))
}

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

/// DNS-over-HTTPS resolver backed by `hickory-resolver 0.26.4` (`https-aws-lc-rs`,
/// `rustls-platform-verifier`; zero `ring`, zero `h3-aws-lc-rs`).
///
/// Every returned `SocketAddr` is validated by [`resolve_and_validate`] before
/// dialing, maintaining identical anti-SSRF / anti-DNS-rebinding guarantees as
/// [`SystemDnsResolver`].
#[derive(Clone)]
pub struct DohDnsResolver {
    inner: Arc<Resolver<TokioRuntimeProvider>>,
    timeout: Duration,
}

impl DohDnsResolver {
    /// Builds a [`DohDnsResolver`] from a validated `https://` endpoint and
    /// IP-literal bootstrap addresses.
    pub fn new(
        endpoint: &str,
        bootstrap_ips: &[IpAddr],
        timeout: Duration,
    ) -> Result<Self, NetError> {
        let (server_name, path) = validate_doh_config(endpoint, bootstrap_ips)?;
        let sni: Arc<str> = Arc::from(server_name.as_str());
        let query_path: Arc<str> = Arc::from(path.as_str());

        let name_servers = bootstrap_ips
            .iter()
            .map(|&ip| NameServerConfig::https(ip, Arc::clone(&sni), Some(Arc::clone(&query_path))))
            .collect();
        let config = ResolverConfig::from_name_servers(name_servers);
        let mut opts = ResolverOpts::default();
        opts.timeout = timeout.min(Duration::from_secs(30));

        let resolver = Resolver::builder_with_config(config, TokioRuntimeProvider::default())
            .with_options(opts)
            .build()
            .map_err(|e| NetError::Dns(format!("failed to initialize DoH resolver: {e}")))?;
        Ok(Self {
            inner: Arc::new(resolver),
            timeout,
        })
    }
}

impl DnsResolver for DohDnsResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        let inner = Arc::clone(&self.inner);
        let timeout = self.timeout;
        Box::pin(async move {
            let trimmed = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                return Ok(vec![SocketAddr::new(ip, port)]);
            }
            let lookup = tokio::time::timeout(timeout, inner.lookup_ip(trimmed))
                .await
                .map_err(|_| NetError::Timeout(format!("DoH lookup timed out for {trimmed}")))?
                .map_err(|e| NetError::Dns(format!("DoH lookup failed for {trimmed}: {e}")))?;

            let addrs: Vec<SocketAddr> =
                lookup.iter().map(|ip| SocketAddr::new(ip, port)).collect();
            if addrs.is_empty() {
                return Err(NetError::Dns(format!(
                    "DoH returned no addresses for {trimmed}"
                )));
            }
            Ok(addrs)
        })
    }
}

struct SwitchableState {
    mode: DnsMode,
    resolver: Arc<dyn DnsResolver>,
}

/// Hot-swappable [`DnsResolver`] allowing live `System <-> DoH` transitions
/// without rebuilding [`crate::SecureHttpTransport`].
#[derive(Clone)]
pub struct SwitchableDnsResolver {
    state: Arc<RwLock<SwitchableState>>,
    timeout: Duration,
}

impl SwitchableDnsResolver {
    /// Wraps an initial resolver (typically [`SystemDnsResolver`]).
    pub fn new(initial: Arc<dyn DnsResolver>, mode: DnsMode, timeout: Duration) -> Self {
        Self {
            state: Arc::new(RwLock::new(SwitchableState {
                mode,
                resolver: initial,
            })),
            timeout,
        }
    }

    /// Creates a default `System` switchable resolver.
    pub fn system_default(timeout: Duration) -> Self {
        Self::new(
            Arc::new(SystemDnsResolver::new(timeout)),
            DnsMode::System,
            timeout,
        )
    }

    /// Returns the currently active [`DnsMode`].
    pub fn mode(&self) -> DnsMode {
        self.state
            .read()
            .map_or(DnsMode::System, |g| g.mode.clone())
    }

    /// Atomically swaps the underlying DNS resolver (`System` or validated `Doh`).
    pub fn set_mode(&self, mode: DnsMode) -> Result<(), NetError> {
        let next_resolver: Arc<dyn DnsResolver> = match &mode {
            DnsMode::System => Arc::new(SystemDnsResolver::new(self.timeout)),
            DnsMode::Doh {
                endpoint,
                bootstrap_ips,
            } => Arc::new(DohDnsResolver::new(endpoint, bootstrap_ips, self.timeout)?),
        };
        let mut guard = self
            .state
            .write()
            .map_err(|_| NetError::Dns("DNS resolver lock poisoned".to_owned()))?;
        guard.mode = mode;
        guard.resolver = next_resolver;
        Ok(())
    }

    /// Installs a custom [`DnsResolver`] directly (useful in deterministic tests).
    pub fn set_custom_resolver(&self, mode: DnsMode, resolver: Arc<dyn DnsResolver>) {
        if let Ok(mut guard) = self.state.write() {
            guard.mode = mode;
            guard.resolver = resolver;
        }
    }
}

impl DnsResolver for SwitchableDnsResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        let current = self.state.read().map_or_else(
            |_| Arc::new(SystemDnsResolver::new(self.timeout)) as Arc<dyn DnsResolver>,
            |g| Arc::clone(&g.resolver),
        );
        Box::pin(async move { current.resolve(host, port).await })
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

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedResolver(Vec<SocketAddr>);

    impl DnsResolver for FixedResolver {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
            let addrs = self.0.clone();
            Box::pin(async move { Ok(addrs) })
        }
    }

    #[test]
    fn doh_config_validation_rejects_http_and_empty_bootstrap() {
        let ip = IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1));
        assert!(validate_doh_config("http://cloudflare-dns.com/dns-query", &[ip]).is_err());
        assert!(validate_doh_config("https://cloudflare-dns.com/dns-query", &[]).is_err());
        assert!(
            validate_doh_config("https://user:pw@cloudflare-dns.com/dns-query", &[ip]).is_err()
        );
        let (host, path) =
            validate_doh_config("https://cloudflare-dns.com/dns-query", &[ip]).expect("valid DoH");
        assert_eq!(host, "cloudflare-dns.com");
        assert_eq!(path, "/dns-query");
    }

    #[tokio::test]
    async fn switchable_resolver_hot_swaps_and_ssrf_blocks_rebinding_ips() {
        let sw = SwitchableDnsResolver::system_default(Duration::from_secs(2));
        assert_eq!(sw.mode(), DnsMode::System);
        // Valid DoH swap succeeds.
        sw.set_mode(DnsMode::cloudflare()).expect("swap to DoH");
        assert!(matches!(sw.mode(), DnsMode::Doh { .. }));
        // Swap back to System.
        sw.set_mode(DnsMode::System).expect("swap to System");
        assert_eq!(sw.mode(), DnsMode::System);

        // Simulated DoH returning loopback / IMDS MUST be blocked at connect-time validation.
        sw.set_custom_resolver(
            DnsMode::cloudflare(),
            Arc::new(FixedResolver(vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                443,
            )])),
        );
        let err = resolve_and_validate(&sw, "evil.example", 443, false)
            .await
            .expect_err("127.0.0.1 must be blocked");
        assert!(matches!(err, NetError::SsrfBlocked(_)));

        sw.set_custom_resolver(
            DnsMode::quad9(),
            Arc::new(FixedResolver(vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
                80,
            )])),
        );
        let err2 = resolve_and_validate(&sw, "imds.example", 80, false)
            .await
            .expect_err("169.254.169.254 must be blocked");
        assert!(matches!(err2, NetError::SsrfBlocked(_)));
    }
}
