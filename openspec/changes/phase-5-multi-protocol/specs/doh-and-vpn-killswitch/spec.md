# doh-and-vpn-killswitch Specification

## Purpose

Defines optional DNS-over-HTTPS resolution (`hickory-resolver 0.26.4`) implementing `dm_core::traits::DnsResolver` with connect-time SSRF parity, cross-platform NIC binding in `dm-platform`, and a fail-closed VPN interface kill-switch covering both TCP and UDP sockets.

## ADDED Requirements

### Requirement: DoH Resolver with Connect-Time SSRF Parity
The `dm-net` crate MUST provide an optional `DnsResolver` backed by `hickory-resolver 0.26.4` (`default-features = false, features = ["tokio", "system-config", "https-aws-lc-rs", "rustls-platform-verifier"]`, zero `h3-aws-lc-rs`, zero `ring`). Every IP returned by DoH MUST pass the identical connect-time SSRF deny-list before any socket connects.

#### Scenario: DoH response pointing to loopback is blocked
- **WHEN** a configured DoH server resolves an external hostname to `127.0.0.1` or `169.254.169.254` with `allow_private_network = false`
- **THEN** `dm-net` refuses the connection identically to system DNS

### Requirement: Cross-Platform NIC Binding with Exact OS Byte Order
The `dm-platform` crate SHALL implement NIC binding via `SO_BINDTODEVICE` on Linux (failing closed on `EPERM` with `CAP_NET_RAW` / local-IP guidance — `OD-5.5`), `IP_BOUND_IF`/`IPV6_BOUND_IF` on macOS, and WinSock2 `IP_UNICAST_IF` (network byte order `ifindex.to_be()`) + `IPV6_UNICAST_IF` (host byte order `ifindex`) on Windows.

#### Scenario: Linux unprivileged `SO_BINDTODEVICE` fails closed
- **WHEN** `bind_interface` is configured on Linux and `setsockopt(SO_BINDTODEVICE)` returns `EPERM`
- **THEN** the connection fails closed with actionable guidance instead of falling back to the default route

#### Scenario: Windows IPv4 and IPv6 unicast interface byte order verified
- **WHEN** running `dm-platform` NIC-binding unit tests on Windows
- **THEN** `IP_UNICAST_IF` passes `ifindex.to_be()` (big-endian) and `IPV6_UNICAST_IF` passes host-order `ifindex`

### Requirement: Fail-Closed VPN Interface Kill-Switch (TCP and UDP Parity)
When `vpn_kill_switch` is `true` and `bind_interface` is set, every outbound TCP and UDP socket (including BEP-15 trackers, DHT, and uTP) MUST bind to that exact interface before connecting or sending. If `librqbit-dht` or `librqbit-utp` cannot accept a pre-bound NIC socket, DHT and uTP MUST be automatically disabled fail-closed while `vpn_kill_switch` is `true`. If the bound interface drops or disappears, active transfers MUST immediately abort/pause with `ErrorCode::InterfaceDown`.

#### Scenario: Bound VPN interface drop aborts transfers with zero default-route fallback
- **WHEN** the configured `bind_interface` transitions down or disappears during an active transfer while `vpn_kill_switch` is `true`
- **THEN** active TCP/UDP transfers stop immediately with `ErrorCode::InterfaceDown` and emit zero packets on the default route

#### Scenario: Unbindable DHT/uTP disabled fail-closed under kill-switch
- **WHEN** `vpn_kill_switch` is `true` with `bind_interface` set and a DHT/uTP sub-crate lacks a pre-bound NIC socket hook
- **THEN** DHT and uTP are disabled automatically rather than sending unbound UDP traffic
