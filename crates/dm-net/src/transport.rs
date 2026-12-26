use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::{Bytes, BytesMut};
use dm_core::error::NetError;
use dm_core::scheduler::BLOCK_SIZE;
use dm_core::traits::{
    BoxFuture, ByteChunkStream, DnsResolver, HttpTransport, ProbeRequest, ProbeResponse,
    RangeRequest,
};
use dm_platform::{NetworkBindingPolicy, NetworkInterface};
use dm_protocol::Redacted;
use dm_protocol::v1::{Http3Mode, ProxySpec};
use http::{HeaderMap, Method, StatusCode};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use url::{Position, Url};

use crate::connector::{SecureRawConnector, TlsRootPolicy};
use crate::dns::{DnsMode, SwitchableDnsResolver, SystemDnsResolver};
use crate::h1_h2::{HyperH1H2Driver, NetworkTimeouts, RawHttpResponse};
use crate::h3_driver::{DEFAULT_HAPPY_EYEBALLS_STAGGER, QuinnH3Driver};
use crate::headers::{
    parse_alt_svc_h3, parse_content_disposition_filename, parse_content_range,
    parse_retry_after_clamped,
};
use crate::login::{AuthRequest, SiteLogins, asks_for_login, site_of};
use crate::pacing::BandwidthPacer;
use crate::redirect::{
    AllowedHosts, MAX_REDIRECT_HOPS, RedirectPolicy, RedirectState, origin_only_referrer,
    same_origin, validate_request_url,
};

/// Request parameters for [`SecureHttpTransport::post_json`].
#[derive(Debug, Clone)]
pub struct JsonPostRequest {
    pub url: String,
    pub body_json: String,
    pub headers: BTreeMap<String, Redacted<String>>,
    pub proxy: Option<ProxySpec>,
    pub allow_private_network: bool,
    pub max_response_bytes: usize,
}

/// Bounded HTTP response returned by [`SecureHttpTransport::get_bounded`] and
/// [`SecureHttpTransport::post_json`].
#[derive(Debug, Clone)]
pub struct SimpleHttpResponse {
    pub status: u16,
    pub final_url: String,
    pub retry_after_secs: Option<u64>,
    pub body: Vec<u8>,
}

/// Bounded single-hop (zero automatic redirect) HTTP response used by cloud/AI
/// resolvers (`hf://`, GitHub Releases, S3) to inspect `302 Location` and custom
/// metadata headers without ever leaking bearer tokens to redirect hosts.
#[derive(Debug, Clone)]
pub struct SingleHopHttpResponse {
    pub status: u16,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Configuration for [`SecureHttpTransport`].
#[derive(Debug, Clone)]
pub struct TransportConfig {
    pub timeouts: NetworkTimeouts,
    pub max_redirect_hops: u8,
    pub allow_https_downgrade: bool,
    pub happy_eyeballs_stagger: Duration,
    pub tls_roots: TlsRootPolicy,
    pub nic: Option<NetworkInterface>,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            timeouts: NetworkTimeouts::default(),
            max_redirect_hops: MAX_REDIRECT_HOPS,
            allow_https_downgrade: false,
            happy_eyeballs_stagger: DEFAULT_HAPPY_EYEBALLS_STAGGER,
            tls_roots: TlsRootPolicy::PlatformVerifier,
            nic: None,
        }
    }
}

/// Unified HTTP/1.1, HTTP/2, and auto-fallback HTTP/3 transport implementing
/// [`HttpTransport`].
#[derive(Clone)]
pub struct SecureHttpTransport {
    h1_h2: HyperH1H2Driver,
    h3: QuinnH3Driver,
    dns: Arc<SwitchableDnsResolver>,
    binding_policy: Arc<RwLock<NetworkBindingPolicy>>,
    pacer: Arc<BandwidthPacer>,
    allowed_hosts: Option<AllowedHosts>,
    logins: Arc<OnceLock<Arc<dyn SiteLogins>>>,
    config: TransportConfig,
}

impl SecureHttpTransport {
    pub fn new(config: TransportConfig) -> Result<Self, NetError> {
        Self::with_resolver(Arc::new(SystemDnsResolver::default()), config)
    }

    pub fn with_resolver(
        resolver: Arc<dyn DnsResolver>,
        config: TransportConfig,
    ) -> Result<Self, NetError> {
        let initial_policy = NetworkBindingPolicy {
            bind_interface: config.nic.clone(),
            vpn_kill_switch: false,
        };
        let binding_policy = Arc::new(RwLock::new(initial_policy));
        let dns = Arc::new(SwitchableDnsResolver::with_binding_policy(
            resolver,
            DnsMode::System,
            config.timeouts.connect,
            Arc::clone(&binding_policy),
        ));
        let shared_resolver: Arc<dyn DnsResolver> = dns.clone();
        let h1_h2 = HyperH1H2Driver::new(
            Arc::clone(&shared_resolver),
            config.tls_roots.clone(),
            config.timeouts,
            Arc::clone(&binding_policy),
        )?;
        let h3 = QuinnH3Driver::with_binding_policy(
            shared_resolver,
            config.tls_roots.clone(),
            config.timeouts,
            Arc::clone(&binding_policy),
        );
        Ok(Self {
            h1_h2,
            h3,
            dns,
            binding_policy,
            pacer: Arc::default(),
            allowed_hosts: None,
            logins: Arc::default(),
            config,
        })
    }

    /// The same transport for requests that may contact only `hosts`, redirects included. Any
    /// other host is refused before it is looked up.
    #[must_use]
    pub fn confined_to(&self, hosts: AllowedHosts) -> Self {
        Self {
            allowed_hosts: Some(hosts),
            ..self.clone()
        }
    }

    /// The same transport with `pacer` for the bodies that are read through it.
    #[must_use]
    pub fn paced_by(&self, pacer: Arc<BandwidthPacer>) -> Self {
        Self {
            pacer,
            ..self.clone()
        }
    }

    fn redirect_policy(&self, allow_private_network: bool) -> RedirectPolicy {
        RedirectPolicy {
            max_hops: self.config.max_redirect_hops,
            allow_https_downgrade: self.config.allow_https_downgrade,
            allow_private_network,
            allowed_hosts: self.allowed_hosts.clone(),
        }
    }

    /// Hot-swaps the active DNS mode (`System` <-> `DoH`) without rebuilding the transport.
    pub fn set_dns_mode(&self, mode: DnsMode) -> Result<(), NetError> {
        self.dns.set_mode(mode)
    }

    /// Returns the currently active [`DnsMode`].
    pub fn dns_mode(&self) -> DnsMode {
        self.dns.mode()
    }

    /// Hot-updates the active NIC binding & fail-closed VPN kill-switch policy.
    pub fn set_network_binding(&self, policy: NetworkBindingPolicy) {
        if let Ok(mut g) = self.binding_policy.write() {
            *g = policy;
        }
    }

    /// Returns a snapshot of the active [`NetworkBindingPolicy`].
    pub fn network_binding(&self) -> NetworkBindingPolicy {
        self.binding_policy
            .read()
            .map_or_else(|_| NetworkBindingPolicy::default(), |g| g.clone())
    }

    /// The proxy for every request that names none, for all clones of this transport. Servers in
    /// the own network are reached without it. When it does not answer, nothing goes past it.
    pub fn set_proxy(&self, proxy: Option<ProxySpec>) -> Result<(), NetError> {
        self.h1_h2.set_default_proxy(proxy)
    }

    /// The proxy from [`Self::set_proxy`].
    #[must_use]
    pub fn proxy(&self) -> Option<Arc<ProxySpec>> {
        self.h1_h2.proxy()
    }

    /// The proxy from [`Self::set_proxy`] that a connection to `host` takes.
    #[must_use]
    pub fn proxy_for(&self, host: &str) -> Option<Arc<ProxySpec>> {
        self.h1_h2.proxy_for(host)
    }

    /// Connects to a server for a protocol other than HTTP, by the same rules and through the
    /// same proxy.
    pub async fn dial(
        &self,
        host: &str,
        port: u16,
        allow_private_network: bool,
    ) -> Result<TcpStream, NetError> {
        self.h1_h2.dial(host, port, allow_private_network).await
    }

    /// For connections by rules of their own. Looks names up as this transport does, and trusts
    /// the same certificates.
    pub fn connector(
        &self,
        proxy: Option<ProxySpec>,
        allow_private_network: bool,
        connect_timeout: Duration,
        binding: NetworkBindingPolicy,
    ) -> Result<SecureRawConnector, NetError> {
        let roots = &self.config.tls_roots;
        let resolver = self.resolver();
        SecureRawConnector::with_rules(
            resolver,
            proxy,
            allow_private_network,
            connect_timeout,
            binding,
            roots,
        )
    }

    /// Who knows the logins of websites, for all clones of this transport. Counts once.
    pub fn set_logins(&self, logins: Arc<dyn SiteLogins>) {
        let _ = self.logins.set(logins);
    }

    /// Exposes the shared DNS resolver handle for non-HTTP protocol drivers.
    pub fn resolver(&self) -> Arc<dyn DnsResolver> {
        self.dns.clone()
    }

    /// The speed limit shared by all clones of this transport. Whoever reads a download body
    /// passes each chunk through it.
    #[must_use]
    pub fn pacer(&self) -> &BandwidthPacer {
        &self.pacer
    }

    /// The same, for [`BandwidthPacer::within`].
    #[must_use]
    pub fn shared_pacer(&self) -> Arc<BandwidthPacer> {
        Arc::clone(&self.pacer)
    }

    /// Exposes the isolated H3 driver (e.g. to inspect circuit-breaker or
    /// `Alt-Svc` state in telemetry and tests).
    pub const fn h3_driver(&self) -> &QuinnH3Driver {
        &self.h3
    }

    /// Fetches a small response (`<= max_bytes`) via manual redirects, returning
    /// the raw HTTP status code (e.g. `200`, `404`, `429`), optional `Retry-After`,
    /// final URL, and body bytes. When `require_same_origin_as` is set, BOTH the
    /// initial URL and every redirect hop must match that origin or the call
    /// fails closed with [`NetError::SsrfBlocked`].
    #[allow(clippy::too_many_arguments)]
    pub async fn get_bounded(
        &self,
        raw_url: &str,
        headers: BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&str>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        require_same_origin_as: Option<&str>,
        max_bytes: usize,
        cancel: CancellationToken,
    ) -> Result<SimpleHttpResponse, NetError> {
        let policy = self.redirect_policy(allow_private_network);
        let initial_url = policy.admit(raw_url)?;
        let anchor_url = match require_same_origin_as {
            Some(anchor) => Some(validate_request_url(anchor, allow_private_network)?),
            None => None,
        };
        if let Some(ref anchor) = anchor_url
            && !same_origin(anchor, &initial_url)
        {
            return Err(NetError::SsrfBlocked(
                "request URL does not match required same-origin anchor".to_owned(),
            ));
        }
        let mut state = RedirectState::new(Method::GET, initial_url, headers, policy);
        let mut current_referrer = referrer_url.map(str::to_owned);

        loop {
            let resp = self
                .send_hop(
                    state.current_method().clone(),
                    state.current_url(),
                    state.headers(),
                    current_referrer.as_deref(),
                    None,
                    None,
                    proxy,
                    allow_private_network,
                    Http3Mode::Disabled,
                    cancel.clone(),
                )
                .await?;
            let status = resp.status.as_u16();
            if RedirectState::is_redirect_status(status) {
                let location = resp
                    .headers
                    .get(http::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or(NetError::HttpStatus { status })?;
                let prev_url = state.current_url().clone();
                state.advance(status, location)?;
                if let Some(ref anchor) = anchor_url
                    && !same_origin(anchor, state.current_url())
                {
                    return Err(NetError::SsrfBlocked(
                        "cross-origin redirect rejected by same-origin policy".to_owned(),
                    ));
                }
                if !same_origin(&prev_url, state.current_url()) {
                    current_referrer = current_referrer.as_deref().and_then(origin_only_referrer);
                }
                continue;
            }
            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let retry_after_secs = resp
                .headers
                .get(http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| parse_retry_after_clamped(s, now_secs));
            let body = read_bounded_body(resp.body, max_bytes).await?;
            return Ok(SimpleHttpResponse {
                status,
                final_url: state.current_url().as_str().to_owned(),
                retry_after_secs,
                body,
            });
        }
    }

    /// Executes a single HTTP(S) `GET` hop (**zero automatic redirects**) through
    /// `dm-net`'s SSRF/TLS/proxy/NIC stack and reads up to `max_bytes` of body.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_single_hop_bounded(
        &self,
        raw_url: &str,
        headers: BTreeMap<String, Redacted<String>>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        max_bytes: usize,
        cancel: CancellationToken,
    ) -> Result<SingleHopHttpResponse, NetError> {
        let url = self.redirect_policy(allow_private_network).admit(raw_url)?;
        let resp = self
            .h1_h2
            .send_once(
                Method::GET,
                &url,
                &headers,
                None,
                None,
                None,
                proxy,
                allow_private_network,
                cancel,
            )
            .await?;
        let status = resp.status.as_u16();
        let mut hdrs = BTreeMap::new();
        for (name, val) in &resp.headers {
            if let Ok(v) = val.to_str() {
                hdrs.insert(name.as_str().to_ascii_lowercase(), v.to_owned());
            }
        }
        let body = if RedirectState::is_redirect_status(status) {
            Vec::new()
        } else {
            read_bounded_body(resp.body, max_bytes).await?
        };
        Ok(SingleHopHttpResponse {
            status,
            url: url.as_str().to_owned(),
            headers: hdrs,
            body,
        })
    }

    /// Sends a JSON `POST` request through [`SecureRawConnector`] with connect-time
    /// SSRF validation and bounded response reading (`<= max_response_bytes`).
    /// Never follows cross-origin redirects with the JSON body or auth headers.
    pub async fn post_json(
        &self,
        req: JsonPostRequest,
        cancel: CancellationToken,
    ) -> Result<SimpleHttpResponse, NetError> {
        let policy = self.redirect_policy(req.allow_private_network);
        let initial_url = policy.admit(&req.url)?;
        let mut state = RedirectState::new(Method::POST, initial_url, req.headers, policy);
        let payload = Bytes::from(req.body_json);
        let max_bytes = req.max_response_bytes.min(1024 * 1024);

        loop {
            let resp = self
                .h1_h2
                .send_post_json_once(
                    state.current_url(),
                    payload.clone(),
                    state.headers(),
                    req.proxy.as_ref(),
                    req.allow_private_network,
                    cancel.clone(),
                )
                .await?;
            let status = resp.status.as_u16();
            if RedirectState::is_redirect_status(status) {
                let location = resp
                    .headers
                    .get(http::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or(NetError::HttpStatus { status })?;
                let prev_url = state.current_url().clone();
                state.advance(status, location)?;
                if !same_origin(&prev_url, state.current_url()) {
                    return Err(NetError::SsrfBlocked(
                        "cross-origin redirect rejected on POST JSON".to_owned(),
                    ));
                }
                continue;
            }
            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let retry_after_secs = resp
                .headers
                .get(http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| parse_retry_after_clamped(s, now_secs));
            let body = read_bounded_body(resp.body, max_bytes).await?;
            return Ok(SimpleHttpResponse {
                status,
                final_url: state.current_url().as_str().to_owned(),
                retry_after_secs,
                body,
            });
        }
    }

    /// Probes a URL with structured cancellation (`CancellationToken`).
    ///
    /// Executes `HEAD` through the manual per-hop redirect engine; if the
    /// server refuses that, falls back automatically to `GET` with
    /// `Range: bytes=0-0`: many servers and nearly all signed links allow only `GET`.
    pub async fn probe_with_cancel(
        &self,
        req: ProbeRequest,
        cancel: CancellationToken,
    ) -> Result<ProbeResponse, NetError> {
        let started = Instant::now();
        let (final_url, raw) = self
            .send_with_redirects(
                Method::HEAD,
                &req.url,
                req.headers.clone(),
                req.referrer_url.as_deref(),
                None,
                None,
                req.proxy.as_ref(),
                req.allow_private_network,
                req.http3_mode,
                cancel.clone(),
            )
            .await?;

        // A busy server is not asked a second time at once.
        let refused = raw.status.is_client_error() || raw.status.is_server_error();
        if refused
            && !matches!(
                raw.status,
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
            )
        {
            let (fallback_url, fallback_raw) = self
                .send_with_redirects(
                    Method::GET,
                    &req.url,
                    req.headers,
                    req.referrer_url.as_deref(),
                    Some((0, 0)),
                    None,
                    req.proxy.as_ref(),
                    req.allow_private_network,
                    req.http3_mode,
                    cancel,
                )
                .await?;
            return build_probe_response(fallback_url, &fallback_raw, started);
        }

        build_probe_response(final_url, &raw, started)
    }

    /// Opens a byte stream with structured cancellation (`CancellationToken`).
    pub async fn open_range_stream_with_cancel(
        &self,
        req: RangeRequest,
        cancel: CancellationToken,
    ) -> Result<Box<dyn ByteChunkStream>, NetError> {
        let (_final_url, raw) = self
            .send_with_redirects(
                Method::GET,
                &req.url,
                req.headers,
                req.referrer_url.as_deref(),
                req.range,
                req.if_range.as_deref(),
                req.proxy.as_ref(),
                req.allow_private_network,
                req.http3_mode,
                cancel,
            )
            .await?;

        classify_status(raw.status, &raw.headers)?;
        Ok(raw.body)
    }

    /// Smart Refresh verification helper: probes the refreshed URL and fetches
    /// strictly at most `<= 1 MiB` (`Range: bytes=0-1048575`, hard-capped at
    /// `1_048_576` bytes even if the server replies `200 OK`) so `dm-core::refresh`
    /// can validate `ETag`, `Content-Length`, and Block-0 `BLAKE3` before resuming.
    pub async fn fetch_refresh_block0(
        &self,
        req: ProbeRequest,
        cancel: CancellationToken,
    ) -> Result<(ProbeResponse, Bytes), NetError> {
        let started = Instant::now();
        let max_bytes = usize::try_from(BLOCK_SIZE).unwrap_or(1_048_576);
        let (final_url, mut raw) = self
            .send_with_redirects(
                Method::GET,
                &req.url,
                req.headers,
                req.referrer_url.as_deref(),
                Some((0, BLOCK_SIZE - 1)),
                None,
                req.proxy.as_ref(),
                req.allow_private_network,
                req.http3_mode,
                cancel,
            )
            .await?;

        let probe = build_probe_response(final_url, &raw, started)?;
        let mut buf = BytesMut::new();
        while buf.len() < max_bytes {
            let Some(chunk_res) = raw.body.next_chunk().await else {
                break;
            };
            let chunk = chunk_res?;
            let remaining = max_bytes.saturating_sub(buf.len());
            let take = chunk.len().min(remaining);
            buf.extend_from_slice(&chunk[..take]);
            if buf.len() >= max_bytes {
                break;
            }
        }
        Ok((probe, buf.freeze()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_with_redirects(
        &self,
        initial_method: Method,
        raw_url: &str,
        headers: BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&str>,
        range: Option<(u64, u64)>,
        if_range: Option<&str>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        http3_mode: Http3Mode,
        cancel: CancellationToken,
    ) -> Result<(Url, RawHttpResponse), NetError> {
        let policy = self.redirect_policy(allow_private_network);
        let initial_url = policy.admit(raw_url)?;
        let mut state = RedirectState::new(initial_method, initial_url, headers, policy);
        let mut current_referrer: Option<String> = referrer_url.map(str::to_owned);

        loop {
            let resp = self
                .send_hop(
                    state.current_method().clone(),
                    state.current_url(),
                    state.headers(),
                    current_referrer.as_deref(),
                    range,
                    if_range,
                    proxy,
                    allow_private_network,
                    http3_mode,
                    cancel.clone(),
                )
                .await?;

            // Record same-host Alt-Svc H3 advertisement if present on HTTPS responses.
            if state.current_url().scheme() == "https"
                && let Some(host) = state.current_url().host_str()
                && let Some(alt_svc_val) = resp.headers.get(http::header::ALT_SVC)
                && let Ok(alt_svc_str) = alt_svc_val.to_str()
            {
                let origin_port = state.current_url().port_or_known_default().unwrap_or(443);
                if let Some(hint) = parse_alt_svc_h3(alt_svc_str, origin_port) {
                    self.h3.record_alt_svc(host, origin_port, hint);
                }
            }

            let status = resp.status.as_u16();
            if RedirectState::is_redirect_status(status) {
                let location = resp
                    .headers
                    .get(http::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or(NetError::HttpStatus { status })?;
                let prev_url = state.current_url().clone();
                state.advance(status, location)?;
                // Cross-origin redirect hygiene (G-P3-2): trim Referer to origin only.
                if !same_origin(&prev_url, state.current_url()) {
                    current_referrer = current_referrer.as_deref().and_then(origin_only_referrer);
                }
                tracing::debug!(
                    hop = state.hops(),
                    status,
                    "following validated HTTP redirect hop"
                );
                continue;
            }

            return Ok((state.current_url().clone(), resp));
        }
    }

    /// One request. When the site asks for a login that is stored, it goes out a second time with
    /// it. A login that the request brings along goes first.
    #[allow(clippy::too_many_arguments)]
    async fn send_hop(
        &self,
        method: Method,
        url: &Url,
        headers: &BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&str>,
        range: Option<(u64, u64)>,
        if_range: Option<&str>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        http3_mode: Http3Mode,
        cancel: CancellationToken,
    ) -> Result<RawHttpResponse, NetError> {
        let send = |headers| {
            self.dispatch_hop(
                method.clone(),
                url,
                headers,
                referrer_url,
                range,
                if_range,
                proxy,
                allow_private_network,
                http3_mode,
                cancel.clone(),
            )
        };
        let brings_one = headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("authorization"));
        let (Some(logins), Some(site), false) = (self.logins.get(), site_of(url), brings_one)
        else {
            return send(headers).await;
        };
        let request = AuthRequest {
            site: &site,
            method: method.as_str(),
            target: &url[Position::BeforePath..Position::AfterQuery],
        };
        let with = |login| {
            let mut headers = headers.clone();
            headers.insert("authorization".to_owned(), login);
            headers
        };
        let known = logins.known(request).map(with);
        let resp = send(known.as_ref().unwrap_or(headers)).await?;
        let Some(challenges) = login_question(&resp) else {
            return Ok(resp);
        };
        drop(resp);
        if known.is_some() {
            logins.refused(&site);
        }
        let Some(login) = logins.answer(request, &challenges).await else {
            return Err(NetError::LoginNeeded { site });
        };
        let headers = with(login);
        let resp = send(&headers).await?;
        if login_question(&resp).is_some() {
            logins.refused(&site);
            return Err(NetError::LoginNeeded { site });
        }
        Ok(resp)
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn dispatch_hop(
        &self,
        method: Method,
        url: &Url,
        headers: &BTreeMap<String, Redacted<String>>,
        referrer_url: Option<&str>,
        range: Option<(u64, u64)>,
        if_range: Option<&str>,
        proxy: Option<&ProxySpec>,
        allow_private_network: bool,
        http3_mode: Http3Mode,
        cancel: CancellationToken,
    ) -> Result<RawHttpResponse, NetError> {
        let h3_target = self.select_h3_target(url, proxy, http3_mode);

        let Some((host, udp_port)) = h3_target else {
            return self
                .h1_h2
                .send_once(
                    method,
                    url,
                    headers,
                    referrer_url,
                    range,
                    if_range,
                    proxy,
                    allow_private_network,
                    cancel,
                )
                .await;
        };

        // Happy Eyeballs H3 -> H2/H1.1 race with `250 ms` H3 head start.
        let h3_cancel = cancel.child_token();
        let h12_cancel = cancel.child_token();

        let h3_fut = self.h3.send_once(
            method.clone(),
            url,
            udp_port,
            headers,
            referrer_url,
            range,
            if_range,
            allow_private_network,
            h3_cancel.clone(),
        );
        tokio::pin!(h3_fut);

        let stagger = self.config.happy_eyeballs_stagger;
        tokio::select! {
            biased;
            h3_res = &mut h3_fut => {
                match h3_res {
                    Ok(resp) => {
                        h12_cancel.cancel();
                        return Ok(resp);
                    }
                    Err(NetError::Cancelled) => return Err(NetError::Cancelled),
                    Err(NetError::SsrfBlocked(msg)) => return Err(NetError::SsrfBlocked(msg)),
                    Err(NetError::Tls(msg)) => {
                        // Never silently downgrade on a TLS certificate validation failure!
                        return Err(NetError::Tls(msg));
                    }
                    Err(err) => {
                        // UDP blocked or QUIC transport error: trip circuit breaker & immediately fall back.
                        tracing::warn!(
                            host = %host,
                            udp_port,
                            error = %err,
                            "HTTP/3 failed; tripping 30-min circuit breaker and falling back to H2/H1.1"
                        );
                        self.h3.trip_circuit_breaker(&host, udp_port);
                        return self.h1_h2.send_once(
                            method,
                            url,
                            headers,
                            referrer_url,
                            range,
                            if_range,
                            proxy,
                            allow_private_network,
                            cancel,
                        ).await;
                    }
                }
            }
            () = tokio::time::sleep(stagger) => {}
        }

        // Stagger elapsed: launch H2/H1.1 concurrently while H3 continues racing.
        let h12_fut = self.h1_h2.send_once(
            method,
            url,
            headers,
            referrer_url,
            range,
            if_range,
            proxy,
            allow_private_network,
            h12_cancel.clone(),
        );
        tokio::pin!(h12_fut);

        tokio::select! {
            h3_res = &mut h3_fut => {
                match h3_res {
                    Ok(resp) => {
                        h12_cancel.cancel();
                        Ok(resp)
                    }
                    Err(NetError::Cancelled) => Err(NetError::Cancelled),
                    Err(NetError::SsrfBlocked(msg)) => Err(NetError::SsrfBlocked(msg)),
                    Err(NetError::Tls(msg)) => Err(NetError::Tls(msg)),
                    Err(_) => {
                        self.h3.trip_circuit_breaker(&host, udp_port);
                        h12_fut.await
                    }
                }
            }
            h12_res = &mut h12_fut => {
                match h12_res {
                    Ok(resp) => {
                        h3_cancel.cancel();
                        self.h3.trip_circuit_breaker(&host, udp_port);
                        Ok(resp)
                    }
                    Err(err @ (NetError::Cancelled | NetError::SsrfBlocked(_) | NetError::Tls(_))) => {
                        h3_cancel.cancel();
                        Err(err)
                    }
                    Err(h12_err) => match h3_fut.await {
                        Ok(resp) => Ok(resp),
                        Err(_) => Err(h12_err),
                    },
                }
            }
        }
    }

    fn select_h3_target(
        &self,
        url: &Url,
        proxy: Option<&ProxySpec>,
        mode: Http3Mode,
    ) -> Option<(String, u16)> {
        if proxy.is_some() || url.scheme() != "https" || mode == Http3Mode::Disabled {
            return None;
        }
        // Never attempt unbound QUIC/UDP while NIC binding or VPN kill-switch is configured.
        if self.network_binding().bind_interface.is_some() {
            return None;
        }
        let host = url.host_str()?.to_owned();
        if self.proxy_for(&host).is_some() {
            return None;
        }
        let origin_port = url.port_or_known_default().unwrap_or(443);

        let udp_port = match mode {
            Http3Mode::Disabled => return None,
            Http3Mode::Prefer => self
                .h3
                .cached_h3_port(&host, origin_port)
                .unwrap_or(origin_port),
            Http3Mode::Auto => self.h3.cached_h3_port(&host, origin_port)?,
        };

        if self.h3.is_circuit_open(&host, udp_port) {
            return None;
        }
        Some((host, udp_port))
    }
}

impl HttpTransport for SecureHttpTransport {
    fn probe(&self, req: ProbeRequest) -> BoxFuture<'_, Result<ProbeResponse, NetError>> {
        Box::pin(self.probe_with_cancel(req, CancellationToken::new()))
    }

    fn open_range_stream(
        &self,
        req: RangeRequest,
    ) -> BoxFuture<'_, Result<Box<dyn ByteChunkStream>, NetError>> {
        Box::pin(self.open_range_stream_with_cancel(req, CancellationToken::new()))
    }
}

/// What a site wants to know when it asks for a name and a password.
fn login_question(resp: &RawHttpResponse) -> Option<Vec<String>> {
    if resp.status != StatusCode::UNAUTHORIZED {
        return None;
    }
    let asked = resp.headers.get_all(http::header::WWW_AUTHENTICATE);
    let asked: Vec<_> = asked
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_owned))
        .collect();
    asks_for_login(&asked).then_some(asked)
}

fn classify_status(status: StatusCode, headers: &HeaderMap) -> Result<(), NetError> {
    let code = status.as_u16();
    match code {
        200..=299 => Ok(()),
        401 | 403 => Err(NetError::AuthExpired { status: code }),
        407 => Err(NetError::ProxyLogin),
        429 | 503 => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let retry_after_secs = headers
                .get(http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| parse_retry_after_clamped(s, now));
            Err(NetError::RateLimited {
                status: code,
                retry_after_secs,
            })
        }
        _ => Err(NetError::HttpStatus { status: code }),
    }
}

fn build_probe_response(
    final_url: Url,
    raw: &RawHttpResponse,
    started: Instant,
) -> Result<ProbeResponse, NetError> {
    classify_status(raw.status, &raw.headers)?;

    let content_range = raw
        .headers
        .get(http::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range);

    let content_length = raw
        .headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let total_bytes = if raw.status == StatusCode::PARTIAL_CONTENT {
        content_range.and_then(|cr| cr.total_len)
    } else {
        content_length
    };

    let accept_ranges_header = raw
        .headers
        .get(http::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("bytes"));

    let accept_ranges = raw.status == StatusCode::PARTIAL_CONTENT || accept_ranges_header;

    let etag = raw
        .headers
        .get(http::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_owned());
    let last_modified = raw
        .headers
        .get(http::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_owned());
    let content_disposition = raw
        .headers
        .get(http::header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition_filename);
    let content_type = raw
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_owned());

    Ok(ProbeResponse {
        final_url: final_url.into(),
        total_bytes,
        accept_ranges,
        etag,
        last_modified,
        content_disposition,
        content_type,
        protocol: raw.protocol,
        ttfb_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

async fn read_bounded_body(
    mut stream: Box<dyn ByteChunkStream>,
    max_bytes: usize,
) -> Result<Vec<u8>, NetError> {
    let mut out = Vec::new();
    while let Some(chunk_res) = stream.next_chunk().await {
        let chunk = chunk_res?;
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(NetError::BodyTooLarge { max_bytes });
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
