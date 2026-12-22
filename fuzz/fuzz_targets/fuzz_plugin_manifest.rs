#![no_main]
//! Untrusted `manifest.json`: parsing never panics, and every accepted manifest upholds the
//! invariants the daemon relies on.

use dm_plugins::manifest::{MAX_HTTP_HOSTS, MAX_MANIFEST_BYTES, Manifest};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(m) = Manifest::parse(data) else {
        return;
    };
    assert!(data.len() <= MAX_MANIFEST_BYTES);
    assert!(m.validate().is_ok());
    assert!(!m.id.contains(['/', '\\', ':']) && !m.id.contains(".."));
    assert!(!m.wasm_file.contains(['/', '\\', ':']) && !m.wasm_file.contains(".."));
    assert!(m.capabilities.http_get_hosts.len() <= MAX_HTTP_HOSTS);
    for h in &m.capabilities.http_get_hosts {
        assert!(!h.contains('*') && h.parse::<std::net::IpAddr>().is_err());
    }
    let signed = m
        .canonical_signed_bytes()
        .expect("validated manifest serialises");
    assert!(!signed.is_empty());
    let again = serde_json::to_vec(&m).expect("serialise");
    if again.len() <= MAX_MANIFEST_BYTES {
        assert_eq!(Manifest::parse(&again).expect("reparse"), m);
    }
});
