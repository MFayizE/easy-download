//! Fail-closed resolution of the remote-listener flags into an immutable [`RemoteConfig`].
//!
//! Pure (no I/O): key-file permissions, PEM parsing and the "at least one API key" check are
//! performed by the daemon after this resolution succeeds.

use std::net::SocketAddr;
use std::path::PathBuf;

use super::cidr::Cidr;
use super::sessions::COOKIE_NAME;
use crate::base_path::validate_base_path;

/// Raw flag values as given on the daemon command line.
#[derive(Debug, Clone, Default)]
pub struct RemoteArgs {
    pub listen: Option<SocketAddr>,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub public_origin: Option<String>,
    pub trust_proxy: bool,
    pub trusted_proxy_cidrs: Option<String>,
    pub insecure_allow_plaintext_remote: bool,
    pub remote_admin: bool,
    pub remote_dest_root: Option<PathBuf>,
    pub base_path: Option<String>,
    pub cookie_suffix: Option<String>,
}

/// A refused configuration; `flag` names the offending command-line flag.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{flag}: {message}")]
pub struct ConfigError {
    pub flag: &'static str,
    pub message: String,
}

fn refuse(flag: &'static str, message: impl Into<String>) -> ConfigError {
    ConfigError {
        flag,
        message: message.into(),
    }
}

/// Resolved, validated remote configuration.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // independent startup switches, not a state machine
pub struct RemoteConfig {
    pub listen: SocketAddr,
    pub tls: bool,
    /// `true` only under `--insecure-allow-plaintext-remote` without TLS.
    pub insecure: bool,
    pub trust_proxy: bool,
    pub trusted_proxy_cidrs: Vec<Cidr>,
    pub remote_admin: bool,
    /// Normalized `https://host[:port]` (only when cookie login is possible).
    pub public_origin: Option<String>,
    /// `POST /v1/auth/session` is served (TLS or trusted HTTPS proxy, origin configured, not insecure).
    pub cookie_login: bool,
    /// Canonical destination root for remote callers (created by the daemon).
    pub dest_root: PathBuf,
    /// Everything is served below this path (validated, no final slash).
    pub base_path: Option<String>,
    /// Name of the session cookie, always with the `__Host-` prefix.
    pub cookie_name: String,
}

impl RemoteConfig {
    /// Applies every startup refusal rule (OQ-6.3, P4, ruling d).
    pub fn resolve(args: &RemoteArgs, default_dest_root: PathBuf) -> Result<Self, ConfigError> {
        let listen = args.listen.ok_or_else(|| {
            refuse(
                "--listen-remote",
                "an address such as 127.0.0.1:8443 is required",
            )
        })?;
        let tls = match (&args.tls_cert, &args.tls_key) {
            (Some(_), Some(_)) => true,
            (None, None) => false,
            (Some(_), None) => {
                return Err(refuse("--tls-key", "required together with --tls-cert"));
            }
            (None, Some(_)) => {
                return Err(refuse("--tls-cert", "required together with --tls-key"));
            }
        };
        let loopback = listen.ip().is_loopback();

        if !tls {
            if loopback {
                if !args.trust_proxy {
                    return Err(refuse(
                        "--trust-proxy",
                        "plaintext loopback listening is only allowed behind a TLS-terminating reverse proxy; \
                         pass --tls-cert/--tls-key or --trust-proxy",
                    ));
                }
            } else if !args.insecure_allow_plaintext_remote {
                return Err(refuse(
                    "--insecure-allow-plaintext-remote",
                    "refusing to listen in plaintext on a non-loopback address; provide --tls-cert/--tls-key",
                ));
            }
        }
        let insecure = !tls && args.insecure_allow_plaintext_remote;

        let explicit_cidrs = match args.trusted_proxy_cidrs.as_deref() {
            Some(raw) => {
                if !args.trust_proxy {
                    return Err(refuse(
                        "--trusted-proxy-cidrs",
                        "only valid together with --trust-proxy",
                    ));
                }
                let list = Cidr::parse_list(raw).map_err(|m| refuse("--trusted-proxy-cidrs", m))?;
                if list.is_empty() {
                    return Err(refuse("--trusted-proxy-cidrs", "list is empty"));
                }
                Some(list)
            }
            None => None,
        };
        let trusted_proxy_cidrs = if args.trust_proxy {
            match explicit_cidrs {
                Some(list) => list,
                None if loopback => Cidr::loopback_defaults(),
                None => {
                    return Err(refuse(
                        "--trusted-proxy-cidrs",
                        "--trust-proxy on a non-loopback address requires explicit trusted CIDRs",
                    ));
                }
            }
        } else {
            Vec::new()
        };

        // Browser cookie login: TLS listener, or plaintext loopback behind a trusted HTTPS proxy.
        let cookie_capable = (tls || (args.trust_proxy && loopback)) && !insecure;
        let (public_origin, cookie_login) = match (&args.public_origin, cookie_capable) {
            (Some(raw), true) => {
                let origin =
                    normalize_public_origin(raw).map_err(|m| refuse("--public-origin", m))?;
                (Some(origin), true)
            }
            _ => (None, false),
        };

        if let Some(base) = &args.base_path {
            validate_base_path(base).map_err(|m| refuse("--base-path", m))?;
        }
        let cookie_name = session_cookie_name(args.cookie_suffix.as_deref())
            .map_err(|m| refuse("--cookie-suffix", m))?;

        Ok(Self {
            listen,
            tls,
            insecure,
            trust_proxy: args.trust_proxy,
            trusted_proxy_cidrs,
            remote_admin: args.remote_admin,
            public_origin,
            cookie_login,
            dest_root: args.remote_dest_root.clone().unwrap_or(default_dest_root),
            base_path: args.base_path.clone(),
            cookie_name,
        })
    }
}

/// `__Host-downdeck_session`, or `__Host-downdeck_session_<suffix>` so that several daemons can share a
/// host: cookies are not separated by port. An empty suffix means none.
pub fn session_cookie_name(suffix: Option<&str>) -> Result<String, &'static str> {
    let suffix = suffix.unwrap_or_default();
    if suffix.is_empty() {
        return Ok(COOKIE_NAME.to_owned());
    }
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    if suffix.len() > 16 || !suffix.bytes().all(allowed) {
        return Err("must be 1 to 16 letters, digits, '_' or '-'");
    }
    Ok(format!("{COOKIE_NAME}_{suffix}"))
}

/// Normalizes a strict `https://host[:port]` origin (lowercase host, default port `443`
/// dropped). Rejects paths, queries, fragments, userinfo, trailing slashes and whitespace.
pub fn normalize_public_origin(raw: &str) -> Result<String, String> {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("HTTPS://"))
        .ok_or("must start with https://")?;
    if rest.is_empty() {
        return Err("missing host".to_owned());
    }
    if rest.bytes().any(|b| {
        b.is_ascii_whitespace()
            || b.is_ascii_control()
            || matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\')
    }) {
        return Err("must be exactly https://host[:port] (no path, query, fragment, userinfo or trailing slash)".to_owned());
    }
    let (host, port) = if let Some(after) = rest.strip_prefix('[') {
        let (h, tail) = after.split_once(']').ok_or("unterminated IPv6 literal")?;
        if h.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("invalid IPv6 literal".to_owned());
        }
        let port = match tail {
            "" => None,
            t => Some(
                t.strip_prefix(':')
                    .ok_or("invalid text after IPv6 literal")?,
            ),
        };
        (format!("[{}]", h.to_ascii_lowercase()), port)
    } else {
        let (h, port) = match rest.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        };
        if h.is_empty()
            || h.len() > 253
            || h.split('.')
                .any(|l| l.is_empty() || l.len() > 63 || l.starts_with('-') || l.ends_with('-'))
            || !h
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return Err("invalid host name".to_owned());
        }
        (h.to_ascii_lowercase(), port)
    };
    let port_suffix = match port {
        None => String::new(),
        Some(p) => {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid port".to_owned());
            }
            let n: u32 = p.parse().map_err(|_| "invalid port".to_owned())?;
            if n == 0 || n > 65535 {
                return Err("invalid port".to_owned());
            }
            if n == 443 {
                String::new()
            } else {
                format!(":{n}")
            }
        }
    };
    Ok(format!("https://{host}{port_suffix}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn args(listen: &str) -> RemoteArgs {
        RemoteArgs {
            listen: Some(listen.parse().unwrap()),
            ..RemoteArgs::default()
        }
    }
    fn tls(mut a: RemoteArgs) -> RemoteArgs {
        a.tls_cert = Some("c.pem".into());
        a.tls_key = Some("k.pem".into());
        a
    }
    fn root() -> PathBuf {
        PathBuf::from("/data/downloads")
    }
    fn flag(a: &RemoteArgs) -> &'static str {
        RemoteConfig::resolve(a, root()).unwrap_err().flag
    }

    #[test]
    fn plaintext_non_loopback_needs_explicit_override() {
        assert_eq!(
            flag(&args("0.0.0.0:8443")),
            "--insecure-allow-plaintext-remote"
        );
        assert_eq!(
            flag(&args("[::]:8443")),
            "--insecure-allow-plaintext-remote"
        );
        let mut a = args("0.0.0.0:8443");
        a.insecure_allow_plaintext_remote = true;
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert!(cfg.insecure && !cfg.tls && !cfg.cookie_login);
    }

    #[test]
    fn plaintext_loopback_needs_trust_proxy() {
        assert_eq!(flag(&args("127.0.0.1:8080")), "--trust-proxy");
        let mut a = args("127.0.0.1:8080");
        a.trust_proxy = true;
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert!(!cfg.insecure && !cfg.tls);
        assert_eq!(cfg.trusted_proxy_cidrs, Cidr::loopback_defaults());
    }

    #[test]
    fn trust_proxy_on_non_loopback_requires_explicit_cidrs() {
        let mut a = tls(args("0.0.0.0:8443"));
        a.trust_proxy = true;
        assert_eq!(flag(&a), "--trusted-proxy-cidrs");
        a.trusted_proxy_cidrs = Some("10.0.0.0/8, 192.168.1.5".into());
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert_eq!(cfg.trusted_proxy_cidrs.len(), 2);
        a.trusted_proxy_cidrs = Some("10.0.0.0/8, bogus".into());
        assert_eq!(flag(&a), "--trusted-proxy-cidrs");
        let mut b = tls(args("127.0.0.1:8443"));
        b.trusted_proxy_cidrs = Some("10.0.0.0/8".into());
        assert_eq!(
            flag(&b),
            "--trusted-proxy-cidrs",
            "cidrs without --trust-proxy"
        );
    }

    #[test]
    fn tls_flags_must_come_in_pairs() {
        let mut a = args("127.0.0.1:8443");
        a.tls_cert = Some("c.pem".into());
        assert_eq!(flag(&a), "--tls-key");
        let mut b = args("127.0.0.1:8443");
        b.tls_key = Some("k.pem".into());
        assert_eq!(flag(&b), "--tls-cert");
        assert_eq!(flag(&RemoteArgs::default()), "--listen-remote");
    }

    #[test]
    fn cookie_login_needs_tls_or_trusted_proxy_and_a_valid_origin() {
        let mut a = tls(args("0.0.0.0:8443"));
        assert!(
            !RemoteConfig::resolve(&a, root()).unwrap().cookie_login,
            "no --public-origin"
        );
        a.public_origin = Some("https://NAS.local:8443".into());
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert!(cfg.cookie_login);
        assert_eq!(cfg.public_origin.as_deref(), Some("https://nas.local:8443"));
        a.public_origin = Some("https://nas.local/".into());
        assert_eq!(flag(&a), "--public-origin");
        // plaintext + insecure override => cookie login off even with an origin
        let mut p = args("0.0.0.0:8443");
        p.insecure_allow_plaintext_remote = true;
        p.public_origin = Some("https://nas.local".into());
        let cfg = RemoteConfig::resolve(&p, root()).unwrap();
        assert!(!cfg.cookie_login && cfg.public_origin.is_none());
    }

    #[test]
    fn origin_normalization_is_strict() {
        assert_eq!(
            normalize_public_origin("https://Example.COM").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            normalize_public_origin("https://example.com:443").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            normalize_public_origin("https://example.com:8443").unwrap(),
            "https://example.com:8443"
        );
        assert_eq!(
            normalize_public_origin("https://[::1]:8443").unwrap(),
            "https://[::1]:8443"
        );
        for bad in [
            "http://example.com",
            "example.com",
            "https://",
            "https://example.com/",
            "https://example.com/x",
            "https://example.com?x=1",
            "https://example.com#f",
            "https://u@example.com",
            "https://u:p@example.com",
            "https://exa mple.com",
            "https://example.com:0",
            "https://example.com:65536",
            "https://example.com:",
            "https://-bad.com",
            "https://exa_mple.com",
            "https://[::1",
            "https://[zzz]",
            "https://example..com",
            "https://example.com\\evil",
        ] {
            assert!(normalize_public_origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn base_path_and_cookie_suffix_are_validated_at_startup() {
        let mut a = tls(args("127.0.0.1:8443"));
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert_eq!(cfg.base_path, None);
        assert_eq!(cfg.cookie_name, "__Host-downdeck_session");
        a.base_path = Some("/downdeck".into());
        a.cookie_suffix = Some("nas-2_B".into());
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert_eq!(cfg.base_path.as_deref(), Some("/downdeck"));
        assert_eq!(cfg.cookie_name, "__Host-downdeck_session_nas-2_B");
        a.cookie_suffix = Some(String::new());
        let cfg = RemoteConfig::resolve(&a, root()).unwrap();
        assert_eq!(cfg.cookie_name, "__Host-downdeck_session");

        for bad in [
            "a b",
            "a;b",
            "a=b",
            "a,b",
            "a.b",
            "a/b",
            "a\"b",
            "a\r\nb",
            "\u{e9}",
            "12345678901234567",
        ] {
            a.cookie_suffix = Some(bad.into());
            assert_eq!(flag(&a), "--cookie-suffix", "{bad:?}");
        }
        a.cookie_suffix = Some("1234567890123456".into());
        assert!(RemoteConfig::resolve(&a, root()).is_ok());
        for bad in [
            "",
            "/",
            "downdeck",
            "/downdeck/",
            "/a/../b",
            "/%64owndeck",
            "/v1",
            "/v1/x",
        ] {
            a.base_path = Some(bad.into());
            assert_eq!(flag(&a), "--base-path", "{bad:?}");
        }
    }

    #[test]
    fn dest_root_defaults_and_overrides() {
        let mut a = tls(args("127.0.0.1:8443"));
        assert_eq!(RemoteConfig::resolve(&a, root()).unwrap().dest_root, root());
        a.remote_dest_root = Some("/srv/dl".into());
        assert_eq!(
            RemoteConfig::resolve(&a, root()).unwrap().dest_root,
            PathBuf::from("/srv/dl")
        );
    }
}
