# Spec Delta: Secure HTTP Transport

## Purpose
Provide an encapsulated, high-throughput HTTP/1.1, HTTP/2, and auto-fallback HTTP/3 transport layer (`dm-net`) with connect-time and proxy-mode SSRF protection, HTTP CONNECT and SOCKS5h proxy support, strict `rustls`/`aws-lc-rs` TLS verification, and manual per-hop redirect sanitization.

## ADDED Requirements

### Requirement: Connect-Time Direct and Proxy-Mode SSRF Validation
`SecureConnector` SHALL resolve hostnames once via `DnsResolver`, validate the exact resolved `SocketAddr` immediately prior to `socket2::Socket::connect()`, and reject loopback, RFC 1918 private, link-local/cloud-metadata (`169.254.0.0/16`, `fe80::/10`), CGNAT, ULA, unspecified, multicast, and IPv4-mapped IPv6 targets unless `--allow-private-network` is explicitly enabled.

#### Scenario: Direct request to loopback or cloud metadata is rejected
- **WHEN** a download targets `http://127.0.0.1:8080/file` or `http://169.254.169.254/latest/meta-data/` without `--allow-private-network`
- **THEN** `dm-net` MUST reject the connection before dialing with `SSRF_BLOCKED`

#### Scenario: Local proxy endpoint is allowed while private target URLs remain blocked
- **WHEN** a user configures a SOCKS5h or HTTP proxy at `127.0.0.1:1080` and downloads a public URL vs `http://127.0.0.1/secret` or `http://foo.localhost/secret`
- **THEN** the transport SHALL allow connecting to the `127.0.0.1:1080` proxy for the public URL AND MUST reject the loopback/private/`.localhost` target URL unless `--allow-private-network` is set

#### Scenario: DNS rebinding TOCTOU is prevented
- **WHEN** a mock `DnsResolver` returns a public IP on first query and `127.0.0.1` on second query
- **THEN** `SecureConnector` MUST dial the exact already-validated `SocketAddr` without re-resolving the hostname

### Requirement: Manual Per-Hop Redirect Sanitization
Automatic HTTP client redirection MUST be disabled. `dm-net` SHALL execute a manual redirect loop bounded to `<= 10` hops, permitting only `http`/`https` schemes, validating SSRF policy on every hop, blocking `https -> http` downgrades by default, and stripping `Authorization`, `Proxy-Authorization`, `Cookie`, `X-Api-Key`, and caller-marked sensitive headers on any `(scheme, host, port)` origin change (`CVE-2026-64684`).

#### Scenario: Cross-origin 307 redirect strips sensitive headers
- **WHEN** Origin A responds with `307 Temporary Redirect` to Origin B and the request carried `Authorization`, `Cookie`, and a custom sensitive header
- **THEN** the follow-up request to Origin B MUST omit all three sensitive headers while preserving `Range` and `If-Range`

#### Scenario: Redirect to loopback IP or non-HTTP scheme is blocked
- **WHEN** a public server responds with `302 Location: http://127.0.0.1/admin` or `302 Location: file:///etc/passwd`
- **THEN** the redirect engine MUST abort with `SSRF_BLOCKED` or `INVALID_URL` without dialing the target

### Requirement: HTTP/1.1, HTTP/2, and Isolated HTTP/3 Happy Eyeballs Fallback
`HttpTransport` SHALL support HTTP/1.1 and HTTP/2 via `hyper` + `hyper-rustls` (`rustls >= 0.23.49`, `aws-lc-rs`, `rustls-platform-verifier`) and isolate HTTP/3 (`quinn 0.11.12` without `ring`, `h3 0.0.9`, `h3-quinn 0.0.12`) behind an opt-in/auto-fallback driver using a `250 ms` Happy Eyeballs stagger (`H3 -> H2 -> H1.1`) and a `30-minute` per-host failure circuit breaker.

#### Scenario: Blocked UDP/443 falls back seamlessly to HTTP/2 or HTTP/1.1
- **WHEN** `http3_mode` is enabled for a host whose UDP/443 packets are dropped
- **THEN** `HttpTransport` SHALL fall back to `HyperH1H2Driver` after `250 ms`, complete the transfer cleanly, and skip H3 attempts for that host during the circuit-breaker TTL

#### Scenario: Invalid TLS certificate is rejected
- **WHEN** a server presents an untrusted self-signed or mismatched-hostname certificate
- **THEN** `HttpTransport` MUST fail the TLS handshake without downloading any response bytes
