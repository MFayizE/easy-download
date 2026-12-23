# bittorrent-and-webseed Specification

## Purpose

Defines the modular, `reqwest`-free BitTorrent driver (`librqbit-*` sub-crates + `dm-net` HTTP/HTTPS trackers + BEP-15 UDP + native BEP-19 WebSeed) with strict BEP-9 bounds, partial-selection pad isolation, BEP-27 privacy enforcement, safe paths, and unconditional OS MOTW propagation.

## Requirements

### Requirement: Modular `reqwest`-Free BitTorrent Stack and Native BEP-19 WebSeed
The `dm-protocols::torrent` module MUST compose BitTorrent support strictly from the `reqwest`-free, `ring`-free, `axum`-free `librqbit-*` sub-crates (`librqbit-sha1-wrapper` using `aws-lc-rs`), routing HTTP/HTTPS trackers and percent-encoded BEP-19 `url-list` / `ws=` WebSeed range requests through `dm-net`. Built-in torrent search engines, indexers, or scrapers MUST remain absent (Non-Goal #4).

#### Scenario: BEP-19 WebSeed completes piece alongside or without swarm peers
- **WHEN** a `.torrent` or magnet URI contains a valid `url-list` or `ws=` HTTP(S) WebSeed URL
- **THEN** each sanitized file path segment is percent-encoded cleanly, fetched via `dm-net` `Range` requests, verified against the torrent piece SHA-1/SHA-256 hash, and committed to disk

#### Scenario: Tracker or WebSeed pointing at loopback is rejected
- **WHEN** a `.torrent` or magnet URI advertises `http://127.0.0.1` as a tracker or BEP-19 WebSeed while `allow_private_network` is `false`
- **THEN** `dm-net` blocks the request via SSRF validation without contacting loopback

### Requirement: BEP-9 Metadata Bounds and Hash Verification
The torrent engine MUST cap `.torrent` files and BEP-9 `ut_metadata` payloads at `<= 16 MiB`, cap total files per torrent at `<= 50,000`, and strictly verify the raw `info` dictionary SHA-1 (v1) or SHA-256 (v2) hash against the magnet `xt=` info-hash before accepting metadata.

#### Scenario: Forged BEP-9 metadata or oversized torrent rejected
- **WHEN** a peer delivers BEP-9 metadata whose raw `info` hash disagrees with `xt=` or exceeds `16 MiB` or `50,000` files
- **THEN** the metadata is rejected immediately and no output files are created

### Requirement: Safe Torrent Paths, Partial-Selection Pad Isolation, and OS MOTW
Every file entry in a multi-file `.torrent` MUST pass `SafeDestPath` and archive-grade path sanitization (rejecting `..`, absolute/UNC paths, Windows reserved names, and `:`/ADS streams). Shared boundary-piece bytes belonging to unselected neighbor files MUST be written strictly to a hidden pad file inside `.ddpart` staging and deleted on completion. OS Mark-of-the-Web (MOTW) MUST be applied unconditionally to every completed selected torrent file.

#### Scenario: Partial file selection never exposes unselected neighbor files
- **WHEN** a user selects only file B from a multi-file torrent whose boundary piece overlaps unselected file A
- **THEN** file A's overlapping bytes are stored only inside a hidden staging pad file that is removed after verification, and file A never appears in the destination directory

#### Scenario: Hostile torrent path rejected and completed file receives MOTW
- **WHEN** a `.torrent` contains a member path `../escape` or `foo.exe:Zone.Identifier`
- **THEN** the torrent is rejected before any write; valid completed selected files receive OS MOTW unconditionally

### Requirement: BEP-27 Private Torrent Enforcement and Default Stop-Seeding
When `info.private == Some(1)`, the engine MUST unconditionally disable DHT, PEX, and LSD. After completion, the default `seed_ratio` MUST be `0.0` (stop seeding immediately) unless the user explicitly opts in to a higher ratio or duration.

#### Scenario: Private torrent disables DHT, PEX, and LSD
- **WHEN** a torrent carrying `info.private = 1` is loaded while global DHT is enabled
- **THEN** DHT, PEX, and LSD remain strictly disabled for that torrent and peers are discovered solely via its declared tracker(s)

#### Scenario: Completed torrent stops seeding by default
- **WHEN** a torrent reaches 100% completion with default settings (`seed_ratio = 0.0`)
- **THEN** uploading stops immediately and the torrent transitions to `Completed`

### Requirement: Interface Binding Parity and In-Flight Kill-Switch Re-Check
The torrent engine MUST interpret `bind_interface` exactly like every other protocol driver (an IP literal binds by local IP, anything else by interface name), MUST enforce the binding policy before any tracker announce or peer/WebSeed dial, and MUST re-validate an armed kill-switch at most once per second while pieces are being fetched.

#### Scenario: Local-IP binding and mid-transfer interface loss
- **WHEN** `bind_interface` is an IP literal, or the bound adapter disappears mid-download while `vpn_kill_switch` is `true`
- **THEN** peers are dialed from that local IP, and the transfer fails closed with a kill-switch error instead of dialing on the default route

### Requirement: UDP Tracker Validated-Address Fallback
BEP-15 UDP tracker announces MUST try every SSRF-validated resolved address in order instead of only the first, MUST skip UDP trackers entirely while the VPN kill-switch and NIC binding are armed, and MUST never contact an address that failed validation.

#### Scenario: First address unreachable
- **WHEN** a tracker host resolves to two validated addresses and the first is unreachable
- **THEN** the announce succeeds via the second address

#### Scenario: Unvalidated address never contacted
- **WHEN** a tracker resolves to one loopback address while `allow_private_network` is `false`
- **THEN** no packet is sent
