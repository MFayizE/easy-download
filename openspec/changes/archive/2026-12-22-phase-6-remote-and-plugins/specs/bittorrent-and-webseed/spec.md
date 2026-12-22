# bittorrent-and-webseed Delta Specification

## ADDED Requirements

### Requirement: UDP Tracker Validated-Address Fallback
BEP-15 UDP tracker announces MUST try every SSRF-validated resolved address in order instead of only the first, MUST skip UDP trackers entirely while the VPN kill-switch and NIC binding are armed, and MUST never contact an address that failed validation.

#### Scenario: First address unreachable
- **WHEN** a tracker host resolves to two validated addresses and the first is unreachable
- **THEN** the announce succeeds via the second address

#### Scenario: Unvalidated address never contacted
- **WHEN** a tracker resolves to one loopback address while `allow_private_network` is `false`
- **THEN** no packet is sent
