use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use dm_core::error::NetError;

/// Validates an IP address against SSRF protections.
///
/// Always canonicalizes IPv4-mapped IPv6 addresses (`::ffff:127.0.0.1` ->
/// `127.0.0.1`) before checking private, loopback, link-local / cloud metadata,
/// CGNAT, ULA, unspecified, multicast, broadcast, and reserved ranges.
pub fn validate_ip(ip: IpAddr, allow_private_network: bool) -> Result<(), NetError> {
    let canonical = ip.to_canonical();
    match canonical {
        IpAddr::V4(v4) => validate_ipv4(v4, allow_private_network),
        IpAddr::V6(v6) => validate_ipv6(v6, allow_private_network),
    }
}

fn validate_ipv4(ip: Ipv4Addr, allow_private_network: bool) -> Result<(), NetError> {
    if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
        return Err(NetError::SsrfBlocked(format!(
            "disallowed non-unicast IPv4 address {ip}"
        )));
    }
    if allow_private_network {
        return Ok(());
    }

    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64; // 100.64.0.0/10
    let is_this_network = o[0] == 0; // 0.0.0.0/8
    let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0; // 192.0.0.0/24
    let is_benchmarking = o[0] == 198 && (o[1] == 18 || o[1] == 19); // 198.18.0.0/15
    let is_reserved = o[0] >= 240; // 240.0.0.0/4

    if ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_documentation()
        || is_cgnat
        || is_this_network
        || is_ietf_protocol
        || is_benchmarking
        || is_reserved
    {
        return Err(NetError::SsrfBlocked(format!(
            "blocked private/loopback/metadata IPv4 address {ip}"
        )));
    }
    Ok(())
}

fn validate_ipv6(ip: Ipv6Addr, allow_private_network: bool) -> Result<(), NetError> {
    if ip.is_unspecified() || ip.is_multicast() {
        return Err(NetError::SsrfBlocked(format!(
            "disallowed non-unicast IPv6 address {ip}"
        )));
    }
    if allow_private_network {
        return Ok(());
    }

    let s = ip.segments();
    let is_ula = (s[0] & 0xfe00) == 0xfc00; // fc00::/7
    let is_link_local = (s[0] & 0xffc0) == 0xfe80; // fe80::/10
    let is_site_local = (s[0] & 0xffc0) == 0xfec0; // fec0::/10 (deprecated)
    let is_documentation = s[0] == 0x2001 && s[1] == 0x0db8; // 2001:db8::/32
    let is_discard = s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0; // 100::/64

    if ip.is_loopback()
        || is_ula
        || is_link_local
        || is_site_local
        || is_documentation
        || is_discard
    {
        return Err(NetError::SsrfBlocked(format!(
            "blocked private/loopback/metadata IPv6 address {ip}"
        )));
    }

    // Check IPv4-embedded prefixes: NAT64 well-known (64:ff9b::/96), NAT64 local-use
    // (64:ff9b:1::/48), IPv4-translated (::ffff:0:0:0/96), and deprecated IPv4-compatible (::/96).
    let is_nat64_well_known =
        s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0;
    let is_nat64_local = s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001;
    let is_ipv4_translated =
        s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0xffff && s[5] == 0;
    let is_ipv4_compatible =
        s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0;

    if is_nat64_well_known || is_nat64_local || is_ipv4_translated || is_ipv4_compatible {
        let embedded = Ipv4Addr::new(
            (s[6] >> 8) as u8,
            (s[6] & 0xff) as u8,
            (s[7] >> 8) as u8,
            (s[7] & 0xff) as u8,
        );
        validate_ipv4(embedded, allow_private_network)?;
    }

    Ok(())
}

/// Whether a server is in the own network, as its address or its name says. The proxy from the
/// settings leads to the internet and not there.
#[must_use]
pub fn is_own_network(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return validate_ip(ip, false).is_err();
    }
    let local = [
        ".localhost",
        ".local",
        ".lan",
        ".home",
        ".internal",
        ".home.arpa",
    ];
    !host.contains('.') || local.iter().any(|end| host.ends_with(end))
}

/// Validates a target hostname before routing through a proxy (or before connect).
///
/// In proxy mode, the user's configured proxy endpoint may legally live on
/// `127.0.0.1` / `::1` / LAN, but the **target** URL and every redirect
/// `Location` MUST still reject literal loopback/private/link-local/metadata
/// IPs and `localhost` / `*.localhost` / cloud metadata hostnames unless
/// `allow_private_network == true`.
pub fn validate_target_host(host: &str, allow_private_network: bool) -> Result<(), NetError> {
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');

    if trimmed.is_empty() {
        return Err(NetError::InvalidUrl("empty target host".to_owned()));
    }
    if trimmed
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'/' || b == b'\\')
    {
        return Err(NetError::InvalidUrl(format!(
            "illegal control or separator byte in host `{trimmed}`"
        )));
    }

    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return validate_ip(ip, allow_private_network);
    }

    if !allow_private_network {
        let lower = trimmed.to_ascii_lowercase();
        if lower == "localhost"
            || lower.ends_with(".localhost")
            || lower == "metadata.google.internal"
            || lower == "metadata.goog"
            || lower == "instance-data"
        {
            return Err(NetError::SsrfBlocked(format!(
                "blocked local/metadata hostname `{trimmed}`"
            )));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_private_loopback_metadata_cgnat_ula_and_ipv4_mapped_v6() {
        let blocked = [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:10.0.0.5",
            "64:ff9b::127.0.0.1",
            "64:ff9b::169.254.169.254",
        ];
        for raw in blocked {
            let ip: IpAddr = raw.parse().expect("valid ip");
            assert!(
                matches!(validate_ip(ip, false), Err(NetError::SsrfBlocked(_))),
                "expected {raw} to be blocked"
            );
        }
    }

    #[test]
    fn allows_public_ips_and_private_when_explicitly_permitted() {
        for raw in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:4700:4700::1111",
        ] {
            let ip: IpAddr = raw.parse().expect("valid ip");
            assert!(validate_ip(ip, false).is_ok(), "expected {raw} allowed");
        }
        let loopback: IpAddr = "127.0.0.1".parse().expect("loopback");
        assert!(validate_ip(loopback, true).is_ok());
        let mapped: IpAddr = "::ffff:127.0.0.1".parse().expect("mapped");
        assert!(validate_ip(mapped, true).is_ok());
    }

    #[test]
    fn target_host_blocks_localhost_subdomains_and_canonicalized_url_ips() {
        for host in [
            "localhost",
            "LOCALHOST.",
            "evil.localhost",
            "127.0.0.1",
            "[::1]",
            "[::ffff:169.254.169.254]",
            "metadata.google.internal",
        ] {
            assert!(
                matches!(
                    validate_target_host(host, false),
                    Err(NetError::SsrfBlocked(_))
                ),
                "expected {host} blocked"
            );
        }

        // Verify `url::Url` canonicalizes decimal/hex IPv4 obfuscations before `validate_target_host`.
        for obfuscated in ["http://2130706433/file", "http://0x7f.0.0.1/file"] {
            let parsed = url::Url::parse(obfuscated).expect("url parse");
            let host = parsed.host_str().expect("host");
            assert!(
                matches!(
                    validate_target_host(host, false),
                    Err(NetError::SsrfBlocked(_))
                ),
                "expected obfuscated URL {obfuscated} (host {host}) blocked"
            );
        }

        assert!(validate_target_host("localhost", true).is_ok());
        assert!(validate_target_host("releases.ubuntu.com", false).is_ok());
    }
}
