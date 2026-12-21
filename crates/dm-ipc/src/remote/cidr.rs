//! Hand-parsed CIDRs and the P4 trusted-proxy client-IP resolution (no new crate).

use std::net::IpAddr;

/// An IPv4 or IPv6 network (`addr/prefix`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    addr: IpAddr,
    prefix: u8,
}

impl Cidr {
    /// Parses `1.2.3.4/24`, `::1/128`; a bare address means a host route (`/32` / `/128`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (ip_part, prefix_part) = match raw.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (raw, None),
        };
        let addr: IpAddr = ip_part.parse().ok()?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix_part {
            Some(p) => {
                if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n: u8 = p.parse().ok()?;
                if n > max {
                    return None;
                }
                n
            }
            None => max,
        };
        Some(Self { addr, prefix })
    }

    /// Parses a comma-separated list; any invalid entry fails the whole list.
    pub fn parse_list(raw: &str) -> Result<Vec<Self>, String> {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Self::parse(s).ok_or_else(|| format!("invalid CIDR `{s}`")))
            .collect()
    }

    /// `127.0.0.1/32` and `::1/128`.
    #[must_use]
    pub fn loopback_defaults() -> Vec<Self> {
        vec![
            Self {
                addr: IpAddr::from([127, 0, 0, 1]),
                prefix: 32,
            },
            Self {
                addr: IpAddr::from([0u16, 0, 0, 0, 0, 0, 0, 1]),
                prefix: 128,
            },
        ]
    }

    /// Whether `ip` lies inside this network (IPv4-mapped IPv6 addresses are unmapped first).
    #[must_use]
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = unmap(ip);
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                masked_eq(&net.octets(), &ip.octets(), self.prefix)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                masked_eq(&net.octets(), &ip.octets(), self.prefix)
            }
            _ => false,
        }
    }
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 @ IpAddr::V4(_) => v4,
    }
}

fn masked_eq(a: &[u8], b: &[u8], prefix: u8) -> bool {
    let full = usize::from(prefix / 8);
    let rem = prefix % 8;
    if a[..full] != b[..full] {
        return false;
    }
    if rem == 0 {
        return true;
    }
    let mask = 0xffu8 << (8 - rem);
    (a[full] & mask) == (b[full] & mask)
}

/// Result of client-IP resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientInfo {
    pub ip: IpAddr,
    /// `true` when forwarded headers were honoured (peer is a trusted proxy).
    pub via_trusted_proxy: bool,
}

/// P4: derive the client IP.
///
/// 1. `trust_proxy` off, or `peer` outside `trusted` => the TCP peer, headers ignored.
/// 2. Otherwise walk the `X-Forwarded-For` entries **right-to-left**, skipping entries that are
///    themselves trusted proxies; the first untrusted entry is the client. An unparsable entry
///    stops the walk and the previous (right-hand, closer to us) hop is used — never the
///    attacker-controlled left-most value. No usable header => the peer.
#[must_use]
pub fn resolve_client(
    peer: IpAddr,
    xff_values: &[&str],
    trust_proxy: bool,
    trusted: &[Cidr],
) -> ClientInfo {
    let direct = ClientInfo {
        ip: unmap(peer),
        via_trusted_proxy: false,
    };
    if !trust_proxy || !trusted.iter().any(|c| c.contains(peer)) {
        return direct;
    }
    let entries: Vec<&str> = xff_values
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();
    let mut candidate = unmap(peer);
    for raw in entries.iter().rev() {
        let Some(ip) = parse_hop(raw) else {
            return ClientInfo {
                ip: candidate,
                via_trusted_proxy: true,
            };
        };
        candidate = unmap(ip);
        if !trusted.iter().any(|c| c.contains(ip)) {
            return ClientInfo {
                ip: candidate,
                via_trusted_proxy: true,
            };
        }
    }
    ClientInfo {
        ip: candidate,
        via_trusted_proxy: true,
    }
}

fn parse_hop(raw: &str) -> Option<IpAddr> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 64 {
        return None;
    }
    raw.parse::<IpAddr>().ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn parses_and_matches_v4_and_v6() {
        let c = Cidr::parse("10.1.2.0/23").unwrap();
        assert!(c.contains(ip("10.1.3.254")));
        assert!(!c.contains(ip("10.1.4.1")));
        assert!(Cidr::parse("::1/128").unwrap().contains(ip("::1")));
        assert!(Cidr::parse("fd00::/8").unwrap().contains(ip("fd12::1")));
        assert!(!Cidr::parse("fd00::/8").unwrap().contains(ip("fe80::1")));
        assert!(Cidr::parse("127.0.0.1").unwrap().contains(ip("127.0.0.1")));
        assert!(Cidr::parse("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        // IPv4-mapped peers are matched against IPv4 networks.
        assert!(
            Cidr::parse("127.0.0.1/32")
                .unwrap()
                .contains(ip("::ffff:127.0.0.1"))
        );
    }

    #[test]
    fn rejects_malformed() {
        for bad in [
            "",
            "1.2.3.4/33",
            "::1/129",
            "1.2.3/24",
            "1.2.3.4/",
            "1.2.3.4/-1",
            "x/8",
            "1.2.3.4/08x",
            "1.2.3.4/9999",
        ] {
            assert!(Cidr::parse(bad).is_none(), "{bad}");
        }
        assert!(Cidr::parse_list("127.0.0.1/32, nope").is_err());
        assert_eq!(Cidr::parse_list("127.0.0.1/32, ::1/128").unwrap().len(), 2);
    }

    #[test]
    fn xff_ignored_without_trust_or_from_untrusted_peer() {
        let trusted = Cidr::loopback_defaults();
        let direct = resolve_client(ip("203.0.113.7"), &["1.2.3.4"], false, &trusted);
        assert_eq!(direct.ip, ip("203.0.113.7"));
        assert!(!direct.via_trusted_proxy);
        let untrusted_peer = resolve_client(ip("203.0.113.7"), &["1.2.3.4"], true, &trusted);
        assert_eq!(untrusted_peer.ip, ip("203.0.113.7"));
        assert!(!untrusted_peer.via_trusted_proxy);
    }

    #[test]
    fn right_to_left_walk_ignores_leftmost_spoof() {
        let trusted = Cidr::loopback_defaults();
        let c = resolve_client(ip("127.0.0.1"), &["6.6.6.6, 203.0.113.9"], true, &trusted);
        assert_eq!(c.ip, ip("203.0.113.9"));
        assert!(c.via_trusted_proxy);
        // multiple header lines are concatenated in order
        let c = resolve_client(ip("127.0.0.1"), &["6.6.6.6", "203.0.113.9"], true, &trusted);
        assert_eq!(c.ip, ip("203.0.113.9"));
    }

    #[test]
    fn walk_strips_trusted_hops_and_stops_at_first_untrusted() {
        let mut trusted = Cidr::loopback_defaults();
        trusted.push(Cidr::parse("10.0.0.0/8").unwrap());
        let c = resolve_client(
            ip("127.0.0.1"),
            &["9.9.9.9, 198.51.100.4, 10.0.0.2, 10.0.0.3"],
            true,
            &trusted,
        );
        assert_eq!(c.ip, ip("198.51.100.4"));
    }

    #[test]
    fn unparsable_entry_stops_the_walk_at_the_previous_hop() {
        let trusted = Cidr::loopback_defaults();
        let c = resolve_client(ip("127.0.0.1"), &["6.6.6.6, garbage"], true, &trusted);
        assert_eq!(c.ip, ip("127.0.0.1"));
        let c = resolve_client(
            ip("127.0.0.1"),
            &["6.6.6.6, 203.0.113.9, junk, 127.0.0.1"],
            true,
            &trusted,
        );
        assert_eq!(c.ip, ip("127.0.0.1"));
        let c = resolve_client(ip("127.0.0.1"), &[""], true, &trusted);
        assert_eq!(c.ip, ip("127.0.0.1"));
    }

    #[test]
    fn all_hops_trusted_resolves_to_leftmost_trusted_hop() {
        let trusted = Cidr::loopback_defaults();
        let c = resolve_client(ip("127.0.0.1"), &["127.0.0.1, ::1"], true, &trusted);
        assert!(c.via_trusted_proxy);
        assert!(trusted.iter().any(|t| t.contains(c.ip)));
    }
}
