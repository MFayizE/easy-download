#![forbid(unsafe_code)]

//! Secure HTTP/1.1, HTTP/2, isolated auto-fallback HTTP/3, proxy, connect-time
//! SSRF, and manual per-hop redirect transport for `Downdeck`.

pub mod connector;
pub mod dns;
pub mod guard;
pub mod h1_h2;
pub mod h3_driver;
pub mod headers;
pub mod login;
pub mod meter;
pub mod pacing;
pub mod proxy;
pub mod redirect;
pub mod ssrf;
pub mod transport;

pub use connector::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_TLS_TIMEOUT, SecureRawConnector, TlsRootPolicy,
    build_rustls_client_config, dial_first_available, dial_tcp_tuned, enforce_binding_policy,
};
pub use dm_core;
pub use dm_platform;
pub use dns::{
    CLOUDFLARE_BOOTSTRAP_IPS, CLOUDFLARE_DOH_ENDPOINT, DEFAULT_DNS_TIMEOUT, DnsMode,
    DohDnsResolver, QUAD9_BOOTSTRAP_IPS, QUAD9_DOH_ENDPOINT, SwitchableDnsResolver,
    SystemDnsResolver, resolve_and_validate, validate_doh_config,
};
pub use guard::{GuardProxy, GuardRules};
pub use h1_h2::{
    DEFAULT_IDLE_READ_TIMEOUT, DEFAULT_TTFB_TIMEOUT, HyperH1H2Driver, NetworkTimeouts,
};
pub use h3_driver::{DEFAULT_HAPPY_EYEBALLS_STAGGER, H3_CIRCUIT_BREAKER_TTL, QuinnH3Driver};
pub use headers::{
    AltSvcH3, ContentRange, MAX_RESPONSE_HEADER_BYTES, MAX_RESPONSE_HEADER_COUNT, MAX_URL_BYTES,
    enforce_response_header_bounds, parse_alt_svc_h3, parse_content_disposition_filename,
    parse_content_range, parse_retry_after_clamped,
};
pub use meter::TransferMeter;
pub use pacing::BandwidthPacer;
pub use redirect::{
    AllowedHosts, MAX_REDIRECT_HOPS, RedirectPolicy, RedirectState, is_sensitive_header,
    origin_only_referrer, referrer_for, same_origin, sanitize_for_final_url, validate_request_url,
};
pub use ssrf::{is_own_network, validate_ip, validate_target_host};
pub use transport::{
    JsonPostRequest, SecureHttpTransport, SimpleHttpResponse, SingleHopHttpResponse,
    TransportConfig,
};
