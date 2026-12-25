use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;

use dm_core::error::NetError;
use dm_protocol::Redacted;
use dm_protocol::allowed_hosts::{HostListProblem, normalize_allowed_hosts};
use http::Method;
use url::{Host, Url};

use crate::headers::MAX_URL_BYTES;
use crate::ssrf::validate_target_host;

/// Hard maximum redirect hops permitted per request.
pub const MAX_REDIRECT_HOPS: u8 = 10;

/// The only hosts a request may contact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedHosts(Arc<[String]>);

impl AllowedHosts {
    /// Checks the list by the rules of [`normalize_allowed_hosts`].
    pub fn new(hosts: &[String]) -> Result<Self, HostListProblem> {
        normalize_allowed_hosts(hosts).map(|hosts| Self(hosts.into()))
    }

    /// Allows no host at all.
    #[must_use]
    pub fn none() -> Self {
        Self(Arc::default())
    }

    #[must_use]
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    /// Fails unless the host of `url` is in the list. Subdomains are other hosts.
    pub fn check(&self, url: &Url) -> Result<(), NetError> {
        let is_ip = |entry: &String, ip: IpAddr| entry.parse::<IpAddr>() == Ok(ip);
        let allowed = match url.host() {
            Some(Host::Domain(name)) => self.0.iter().any(|h| h.eq_ignore_ascii_case(name)),
            Some(Host::Ipv4(ip)) => self.0.iter().any(|h| is_ip(h, ip.into())),
            Some(Host::Ipv6(ip)) => self.0.iter().any(|h| is_ip(h, ip.into())),
            None => false,
        };
        if allowed {
            Ok(())
        } else {
            Err(NetError::SsrfBlocked(format!(
                "host `{}` is not in the download's allowed hosts",
                url.host_str().unwrap_or_default()
            )))
        }
    }
}

/// Policy governing manual per-hop redirect resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectPolicy {
    pub max_hops: u8,
    pub allow_https_downgrade: bool,
    pub allow_private_network: bool,
    /// `None` allows every host.
    pub allowed_hosts: Option<AllowedHosts>,
}

impl RedirectPolicy {
    /// Checks a URL before it is looked up or contacted: the first one and every redirect target.
    pub fn admit(&self, raw: &str) -> Result<Url, NetError> {
        let url = validate_request_url(raw, self.allow_private_network)?;
        if let Some(hosts) = &self.allowed_hosts {
            hosts.check(&url)?;
        }
        Ok(url)
    }
}

impl Default for RedirectPolicy {
    fn default() -> Self {
        Self {
            max_hops: MAX_REDIRECT_HOPS,
            allow_https_downgrade: false,
            allow_private_network: false,
            allowed_hosts: None,
        }
    }
}

/// Validates and parses an initial or redirected target URL (`http`/`https`
/// only, `<= 8 KiB`, valid host, target-host SSRF pre-check).
pub fn validate_request_url(raw: &str, allow_private_network: bool) -> Result<Url, NetError> {
    if raw.len() > MAX_URL_BYTES {
        return Err(NetError::InvalidUrl(format!(
            "URL length {} exceeds {} byte limit",
            raw.len(),
            MAX_URL_BYTES
        )));
    }
    let parsed =
        Url::parse(raw).map_err(|err| NetError::InvalidUrl(format!("malformed URL: {err}")))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(NetError::InvalidUrl(format!(
                "disallowed URL scheme `{other}`"
            )));
        }
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| NetError::InvalidUrl("URL is missing host".to_owned()))?;
    validate_target_host(host, allow_private_network)?;
    Ok(parsed)
}

/// Returns `true` if `header_name` is a known sensitive credential/session
/// header that MUST be stripped on cross-origin redirects (`CVE-2026-64684`).
pub fn is_sensitive_header(name: &str) -> bool {
    !is_safe_cross_origin_header(name)
}

/// Strict allowlist of non-sensitive request headers permitted to cross origins.
///
/// Because caller-supplied `req.headers` are wrapped in `Redacted<String>` and
/// may carry arbitrary custom session/API headers (e.g. `X-Session-Token`,
/// `X-Api-Key`), cross-origin redirects default-deny everything outside this
/// minimal allowlist (`Range` and `If-Range` are typed fields preserved separately).
fn is_safe_cross_origin_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "accept" | "accept-language" | "cache-control" | "pragma" | "user-agent"
    )
}

/// Returns `true` iff both URLs share identical `(scheme, host, effective_port)`.
pub fn same_origin(a: &Url, b: &Url) -> bool {
    let scheme_eq = a.scheme().eq_ignore_ascii_case(b.scheme());
    let host_eq = match (a.host_str(), b.host_str()) {
        (Some(ha), Some(hb)) => ha.eq_ignore_ascii_case(hb),
        _ => false,
    };
    let port_eq = a.port_or_known_default() == b.port_or_known_default();
    scheme_eq && host_eq && port_eq
}

/// Trims an HTTP(S) `Referer` URL to origin-only (`scheme://host[:port]/`) for
/// cross-origin redirect hops (Phase 3 G-P3-2).
///
/// Strips userinfo, path, query string, and fragment. Returns `None` for
/// malformed URLs, non-http(s) schemes, or opaque origins.
pub fn origin_only_referrer(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let origin = parsed.origin();
    if !origin.is_tuple() {
        return None;
    }
    Some(format!("{}/", origin.ascii_serialization()))
}

/// What a request to `target` may say about the page it comes from, as in a browser: the address for
/// the same site, and only the site for another one. The address of a page can hold a secret.
#[must_use]
pub fn referrer_for(target: &Url, referrer: &str) -> Option<String> {
    let mut page = Url::parse(referrer).ok()?;
    if !matches!(page.scheme(), "http" | "https") || page.origin() != target.origin() {
        return origin_only_referrer(referrer);
    }
    page.set_fragment(None);
    page.set_username("").ok()?;
    page.set_password(None).ok()?;
    Some(page.into())
}

/// Sanitizes caller-supplied `referrer_url` and `headers` when opening subsequent
/// range/stream requests directly against a probe's resolved `final_url`.
///
/// Prevents cross-origin credential and `Referer` leaks (`CVE-2026-64684` + G-P3-2)
/// whenever the initial probe followed a cross-origin redirect hop. Fails closed
/// (strips sensitive headers & trims referrer) if either URL cannot be parsed.
pub fn sanitize_for_final_url(
    original_url: &str,
    final_url: &str,
    referrer_url: Option<&str>,
    headers: &BTreeMap<String, Redacted<String>>,
) -> (Option<String>, BTreeMap<String, Redacted<String>>) {
    let is_same = match (Url::parse(original_url), Url::parse(final_url)) {
        (Ok(orig), Ok(fin)) => same_origin(&orig, &fin),
        _ => false,
    };
    if is_same {
        return (referrer_url.map(str::to_owned), headers.clone());
    }
    let trimmed_ref = referrer_url.and_then(origin_only_referrer);
    let safe_headers = headers
        .iter()
        .filter(|(k, _)| !is_sensitive_header(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (trimmed_ref, safe_headers)
}

/// Manual per-hop redirect state machine tracking hops, cycle detection,
/// method updates, and cross-origin sensitive header stripping.
#[derive(Debug)]
pub struct RedirectState {
    policy: RedirectPolicy,
    hops: u8,
    visited: HashSet<(String, String)>,
    current_method: Method,
    current_url: Url,
    headers: BTreeMap<String, Redacted<String>>,
}

impl RedirectState {
    pub fn new(
        method: Method,
        initial_url: Url,
        headers: BTreeMap<String, Redacted<String>>,
        policy: RedirectPolicy,
    ) -> Self {
        let mut visited = HashSet::new();
        visited.insert((method.as_str().to_owned(), initial_url.as_str().to_owned()));
        Self {
            policy,
            hops: 0,
            visited,
            current_method: method,
            current_url: initial_url,
            headers,
        }
    }

    pub const fn current_method(&self) -> &Method {
        &self.current_method
    }

    pub const fn current_url(&self) -> &Url {
        &self.current_url
    }

    pub const fn headers(&self) -> &BTreeMap<String, Redacted<String>> {
        &self.headers
    }

    pub const fn hops(&self) -> u8 {
        self.hops
    }

    /// Returns `true` for HTTP redirect status codes handled by the engine.
    pub const fn is_redirect_status(status: u16) -> bool {
        matches!(status, 301 | 302 | 303 | 307 | 308)
    }

    /// Advances the state machine by one validated redirect hop.
    ///
    /// Enforces:
    /// - Hard hop cap (`<= max_hops`)
    /// - URL length `<= 8 KiB` and `http`/`https` scheme allowlist
    /// - Default block on `https -> http` downgrade
    /// - Target-host SSRF validation, and the host list if the policy has one
    /// - Cycle detection on `(method, normalized_url)`
    /// - `301`/`302`/`303` -> `GET` (or preserve `HEAD` on `301`/`302`? RFC 9110:
    ///   `HEAD` stays `HEAD` on `301`/`302`/`307`/`308`; `303` switches to `GET`
    ///   except `HEAD` stays `HEAD` per RFC 9110 §15.4.4!)
    /// - Cross-origin stripping of sensitive headers (`CVE-2026-64684`) while
    ///   preserving `Range` and `If-Range`.
    pub fn advance(&mut self, status: u16, location: &str) -> Result<(), NetError> {
        if self.hops >= self.policy.max_hops {
            return Err(NetError::TooManyRedirects(self.policy.max_hops));
        }

        if location.len() > MAX_URL_BYTES {
            return Err(NetError::InvalidUrl(
                "redirect Location header exceeded 8 KiB limit".to_owned(),
            ));
        }

        let next_url = self.current_url.join(location.trim()).map_err(|err| {
            NetError::InvalidUrl(format!("invalid redirect Location `{location}`: {err}"))
        })?;
        let next_url = self.policy.admit(next_url.as_str())?;

        if self.current_url.scheme() == "https"
            && next_url.scheme() == "http"
            && !self.policy.allow_https_downgrade
        {
            return Err(NetError::InsecureDowngrade);
        }

        let next_method = match status {
            301..=303 => {
                if self.current_method == Method::HEAD {
                    Method::HEAD
                } else {
                    Method::GET
                }
            }
            307 | 308 => self.current_method.clone(),
            _ => {
                return Err(NetError::HttpStatus { status });
            }
        };

        let key = (
            next_method.as_str().to_owned(),
            next_url.as_str().to_owned(),
        );
        if !self.visited.insert(key) {
            return Err(NetError::RedirectLoop);
        }

        // Cross-origin credential hygiene (CVE-2026-64684): strip all sensitive headers
        // on any (scheme, host, port) change; preserve Range / If-Range.
        if !same_origin(&self.current_url, &next_url) {
            self.headers.retain(|k, _| !is_sensitive_header(k));
        }

        self.hops += 1;
        self.current_method = next_method;
        self.current_url = next_url;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_sensitive_headers_on_cross_origin_redirect_and_preserves_range() {
        let mut headers = BTreeMap::new();
        headers.insert(
            "Authorization".to_owned(),
            Redacted::new("Bearer secret".to_owned()),
        );
        headers.insert(
            "Cookie".to_owned(),
            Redacted::new("sid=supersecret".to_owned()),
        );
        headers.insert(
            "Proxy-Authorization".to_owned(),
            Redacted::new("Basic xxx".to_owned()),
        );
        headers.insert("X-Api-Key".to_owned(), Redacted::new("k-123".to_owned()));
        headers.insert(
            "X-Custom-Secret".to_owned(),
            Redacted::new("custom-secret-val".to_owned()),
        );
        headers.insert(
            "Accept-Language".to_owned(),
            Redacted::new("en-US".to_owned()),
        );

        let start = validate_request_url("https://origin-a.example/file.bin", false).expect("url");
        let mut state = RedirectState::new(Method::GET, start, headers, RedirectPolicy::default());

        // Same-origin hop preserves sensitive headers.
        state.advance(307, "/v2/file.bin").expect("same-origin hop");
        assert!(state.headers().contains_key("Authorization"));
        assert!(state.headers().contains_key("Cookie"));
        assert!(state.headers().contains_key("X-Custom-Secret"));

        // Cross-origin hop strips all sensitive & custom redacted headers, preserving safe allowlisted headers.
        state
            .advance(308, "https://cdn-b.example/file.bin")
            .expect("cross-origin hop");
        assert!(!state.headers().contains_key("Authorization"));
        assert!(!state.headers().contains_key("Cookie"));
        assert!(!state.headers().contains_key("Proxy-Authorization"));
        assert!(!state.headers().contains_key("X-Api-Key"));
        assert!(!state.headers().contains_key("X-Custom-Secret"));
        assert!(state.headers().contains_key("Accept-Language"));
    }

    #[test]
    fn blocks_downgrade_non_http_scheme_ssrf_loops_and_excess_hops() {
        let start = validate_request_url("https://a.example/1", false).expect("url");
        let mut st = RedirectState::new(
            Method::GET,
            start,
            BTreeMap::new(),
            RedirectPolicy::default(),
        );
        assert_eq!(
            st.advance(302, "http://a.example/1"),
            Err(NetError::InsecureDowngrade)
        );
        assert!(matches!(
            st.advance(302, "file:///etc/passwd"),
            Err(NetError::InvalidUrl(_))
        ));
        assert!(matches!(
            st.advance(302, "https://127.0.0.1/secret"),
            Err(NetError::SsrfBlocked(_))
        ));

        // Cycle detection.
        st.advance(302, "https://a.example/2").expect("hop 1");
        assert_eq!(
            st.advance(302, "https://a.example/1"),
            Err(NetError::RedirectLoop)
        );

        // Max hops cap.
        let mut hop_st = RedirectState::new(
            Method::GET,
            validate_request_url("https://a.example/h0", false).expect("url"),
            BTreeMap::new(),
            RedirectPolicy::default(),
        );
        for i in 1..=MAX_REDIRECT_HOPS {
            hop_st
                .advance(302, &format!("https://a.example/h{i}"))
                .expect("hop within cap");
        }
        assert_eq!(
            hop_st.advance(302, "https://a.example/overflow"),
            Err(NetError::TooManyRedirects(MAX_REDIRECT_HOPS))
        );
    }

    #[test]
    fn another_site_learns_only_which_site_a_page_is_on() {
        let target = Url::parse("https://a.example/file.zip").expect("target");
        for (page, sent) in [
            (
                "https://u:p@a.example/doc?t=1#part",
                Some("https://a.example/doc?t=1"),
            ),
            (
                "https://b.example/doc?token=1#part",
                Some("https://b.example/"),
            ),
            ("http://a.example/doc?token=1", Some("http://a.example/")),
            ("file:///C:/doc.html", None),
            ("not a url", None),
        ] {
            assert_eq!(referrer_for(&target, page).as_deref(), sent, "{page}");
        }
    }

    #[test]
    fn trims_cross_origin_referrer_to_origin_only() {
        assert_eq!(
            origin_only_referrer("https://origin.example/secret/path?token=xyz#frag").as_deref(),
            Some("https://origin.example/")
        );
        assert_eq!(
            origin_only_referrer("http://127.0.0.1:8080/a/b?c=d").as_deref(),
            Some("http://127.0.0.1:8080/")
        );
        assert_eq!(
            origin_only_referrer("https://user:pass@origin.example:443/private?x=1").as_deref(),
            Some("https://origin.example/")
        );
        assert_eq!(origin_only_referrer("ftp://origin.example/a"), None);
        assert_eq!(origin_only_referrer("not a url"), None);
    }
}
