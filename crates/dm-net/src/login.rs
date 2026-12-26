//! Logins of websites. A server that answers `401` says how it wants to be asked. Who knows the
//! names and passwords, and how such an answer is computed, is not the business of this crate.

use dm_core::traits::BoxFuture;
use dm_protocol::Redacted;
use url::Url;

/// A request that needs an `Authorization` header.
#[derive(Debug, Clone, Copy)]
pub struct AuthRequest<'a> {
    /// From [`site_of`]. A login is for one site and never goes to another one.
    pub site: &'a str,
    pub method: &'a str,
    /// The path with the query, as it is sent.
    pub target: &'a str,
}

/// Knows the logins of websites.
pub trait SiteLogins: Send + Sync {
    /// The header for a site that has accepted a login before. Saves the question.
    fn known(&self, request: AuthRequest<'_>) -> Option<Redacted<String>>;

    /// The header after a `401` with these `WWW-Authenticate` headers. `None` without a login for
    /// this site, or when the server wants something else.
    fn answer<'a>(
        &'a self,
        request: AuthRequest<'a>,
        challenges: &'a [String],
    ) -> BoxFuture<'a, Option<Redacted<String>>>;

    /// The server did not take what [`SiteLogins::answer`] gave.
    fn refused(&self, site: &str);
}

/// What a login belongs to: the scheme, the host and the port, such as `https://example.com` or
/// `sftp://nas:2222`. The usual port of a scheme is left out.
#[must_use]
pub fn site_of(url: &Url) -> Option<String> {
    let scheme = url.scheme();
    let usual = match scheme {
        "http" => 80,
        "https" => 443,
        "ftp" => 21,
        "ftps" => 990,
        "sftp" => 22,
        _ => return None,
    };
    let host = url.host_str().filter(|host| !host.is_empty())?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    Some(match url.port().filter(|port| *port != usual) {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// Whether a server asks for a name and a password in a way that this program knows.
#[must_use]
pub fn asks_for_login(challenges: &[String]) -> bool {
    challenges.iter().any(|header| {
        let header = header.to_ascii_lowercase();
        ["basic", "digest"].iter().any(|scheme| {
            header.match_indices(scheme).any(|(at, _)| {
                let before = header[..at].trim_end();
                let after = header[at + scheme.len()..].chars().next();
                (before.is_empty() || before.ends_with(','))
                    && after.is_none_or(|c| c == ' ' || c == ',')
            })
        })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_its_scheme_host_and_port() {
        for (url, site) in [
            ("https://Example.com/a?b#c", "https://example.com"),
            ("https://example.com:443/", "https://example.com"),
            ("http://example.com:443/", "http://example.com:443"),
            ("http://user:word@nas:8080/x", "http://nas:8080"),
            ("sftp://me@NAS:22/x", "sftp://nas"),
            ("sftp://nas:2222/x", "sftp://nas:2222"),
            ("ftp://nas./x", "ftp://nas"),
            ("http://[::1]:81/x", "http://[::1]:81"),
        ] {
            assert_eq!(site_of(&Url::parse(url).unwrap()).unwrap(), site, "{url}");
        }
        assert_eq!(site_of(&Url::parse("magnet:?xt=1").unwrap()), None);
    }

    #[test]
    fn only_a_question_for_a_name_and_a_password_is_one() {
        for (header, asks) in [
            ("Basic realm=\"x\"", true),
            ("basic", true),
            ("Negotiate, Digest realm=\"x\", nonce=\"y\"", true),
            ("Bearer realm=\"Basic access\"", false),
            ("Bearer error=\"basic\"", false),
            ("Basics realm=\"x\"", false),
            ("Negotiate", false),
        ] {
            assert_eq!(asks_for_login(&[header.to_owned()]), asks, "{header}");
        }
    }
}
