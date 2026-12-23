//! The host list that a caller may attach to a download, shared by the daemon and its clients.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

/// How many hosts one list may hold.
pub const MAX_ALLOWED_HOSTS: usize = 16;
/// Longest DNS name.
const MAX_HOST_BYTES: usize = 253;

/// Why a host list is refused. Entries never appear in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostListProblem {
    /// An empty list would allow nothing; leave the field out to allow every host.
    Empty,
    TooMany,
    InvalidHost,
}

impl fmt::Display for HostListProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("allowed_hosts must not be empty"),
            Self::TooMany => write!(f, "allowed_hosts has more than {MAX_ALLOWED_HOSTS} entries"),
            Self::InvalidHost => f.write_str(
                "allowed_hosts entries must be exact host names or IP addresses, \
                 without a wildcard, scheme, port or path",
            ),
        }
    }
}

impl std::error::Error for HostListProblem {}

/// Checks a list and returns it in lower case.
///
/// An entry is an ASCII DNS name (punycode for international names), an IPv4 address or an IPv6
/// address without brackets.
pub fn normalize_allowed_hosts(hosts: &[String]) -> Result<Vec<String>, HostListProblem> {
    if hosts.is_empty() {
        return Err(HostListProblem::Empty);
    }
    if hosts.len() > MAX_ALLOWED_HOSTS {
        return Err(HostListProblem::TooMany);
    }
    hosts
        .iter()
        .map(|host| {
            is_exact_host(host)
                .then(|| host.to_ascii_lowercase())
                .ok_or(HostListProblem::InvalidHost)
        })
        .collect()
}

fn is_exact_host(host: &str) -> bool {
    if host.is_empty() || host.len() > MAX_HOST_BYTES {
        return false;
    }
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    let labels_are_valid = host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    labels_are_valid && !ends_in_a_number(host)
}

/// URLs read such a host as an IPv4 address in another notation, so it could never match.
fn ends_in_a_number(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or(host);
    let hex = last
        .strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()));
    (hex || last.bytes().all(|b| b.is_ascii_digit())) && host.parse::<Ipv4Addr>().is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(hosts: &[&str]) -> Result<Vec<String>, HostListProblem> {
        normalize_allowed_hosts(&hosts.iter().map(|h| (*h).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn exact_hosts_are_accepted_in_lower_case() {
        assert_eq!(
            check(&[
                "Example.COM",
                "localhost",
                "xn--bcher-kva.example",
                "192.0.2.7",
                "2001:DB8::1"
            ]),
            Ok([
                "example.com",
                "localhost",
                "xn--bcher-kva.example",
                "192.0.2.7",
                "2001:db8::1"
            ]
            .map(str::to_owned)
            .to_vec())
        );
    }

    #[test]
    fn anything_but_an_exact_host_is_refused() {
        for bad in [
            "",
            "*",
            "*.example.com",
            ".example.com",
            "example.com.",
            "example..com",
            "example.com:443",
            "https://example.com",
            "example.com/",
            "example.com/path",
            "user@example.com",
            "exa mple.com",
            " example.com",
            "example.com\n",
            "example.com\0",
            "bücher.example",
            "-example.com",
            "example-.com",
            "exa_mple.com",
            "[::1]",
            "::1]",
            "127.1",
            "0x7f000001",
            "example.0x7f",
            "192.0.2.256",
            "192.0.2.0/24",
        ] {
            assert_eq!(check(&[bad]), Err(HostListProblem::InvalidHost), "{bad:?}");
        }
        let long_label = format!("{}.example", "a".repeat(64));
        assert_eq!(check(&[&long_label]), Err(HostListProblem::InvalidHost));
        let long_name = "a.".repeat(127) + "com";
        assert_eq!(check(&[&long_name]), Err(HostListProblem::InvalidHost));
    }

    #[test]
    fn the_list_holds_one_to_sixteen_hosts() {
        assert_eq!(check(&[]), Err(HostListProblem::Empty));
        assert!(check(&["a.example"; MAX_ALLOWED_HOSTS]).is_ok());
        assert_eq!(
            check(&["a.example"; MAX_ALLOWED_HOSTS + 1]),
            Err(HostListProblem::TooMany)
        );
    }
}
