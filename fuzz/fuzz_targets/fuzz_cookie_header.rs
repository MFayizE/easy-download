#![no_main]

//! Phase 6: `Cookie` header parsing, session-token shape and the P4 trusted-proxy
//! `X-Forwarded-For` walk must never panic, never return text that was not in the header, and
//! never let a forwarded header move a client when the peer is not a trusted proxy.

use std::net::IpAddr;

use dm_ipc::remote::cidr::{Cidr, resolve_client};
use dm_ipc::remote::sessions::{COOKIE_NAME, is_token_shape, parse_cookie};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    if let Some(value) = parse_cookie(text, COOKIE_NAME) {
        assert!(
            text.contains(value),
            "cookie value not taken from the header"
        );
        assert!(!value.contains(';'), "cookie value spans a separator");
        assert!(text.len() <= 4096, "oversized Cookie header accepted");
        let _ = is_token_shape(value);
    }

    // CIDR lists and forwarded-for chains (split the input into a CIDR line and an XFF line).
    let (cidr_line, xff_line) = text.split_once('\n').unwrap_or((text, text));
    let _ = Cidr::parse(cidr_line);
    let trusted = Cidr::parse_list(cidr_line).unwrap_or_else(|_| Cidr::loopback_defaults());

    let peer: IpAddr = "203.0.113.7".parse().expect("literal");
    let untrusted_peer = resolve_client(peer, &[xff_line], true, &Cidr::loopback_defaults());
    assert_eq!(
        untrusted_peer.ip, peer,
        "forwarded headers honoured for an untrusted peer"
    );
    assert!(!untrusted_peer.via_trusted_proxy);

    let off = resolve_client(IpAddr::from([127, 0, 0, 1]), &[xff_line], false, &trusted);
    assert_eq!(
        off.ip,
        IpAddr::from([127, 0, 0, 1]),
        "trust_proxy=false must ignore headers"
    );

    let _ = resolve_client(
        IpAddr::from([127, 0, 0, 1]),
        &[xff_line, cidr_line],
        true,
        &trusted,
    );
});
