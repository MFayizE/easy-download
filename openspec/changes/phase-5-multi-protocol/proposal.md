# Proposal: Phase 5 — Multi-Protocol Drivers, AI/Cloud Resolvers, DoH & VPN Kill-Switch

> **Gate 1 Status:** Draft for Architect Review — **NO `Cargo.toml` edits or Phase 5 code yet.**

## Why

EASY DOWNLOAD (`ezdl`) already handles HTTP/1.1, HTTP/2, isolated HTTP/3, browser capture, media streams, safe archive extraction, and post-download automation across all 6 Tier-1 platforms (`11.84 MB` Linux `.deb`, `7.17 MB` Windows NSIS). Phase 5 delivers the remaining multi-protocol core planned in `01_PRODUCT_SCOPE_AND_SLOS.md` §6 and `09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md`:

1. **Multi-Mirror Swarming & Metalink (`.meta4` RFC 5854 / `.metalink` v3)** with per-piece verification.
2. **BitTorrent, Magnet Links & Native BEP-19 WebSeeds** (`url-list` / `ws=`), built without `reqwest`, `ring`, or search/indexer scrapers (Non-Goal #4).
3. **SFTP (`russh` + `russh-sftp`) & FTPS (`suppaftp`)** implementing `ProtocolDriver` with strict host-key verification and TLS-by-default.
4. **Zero-SDK S3 / R2 / GCS (AWS SigV4), Hugging Face Hub (`hf://`), and GitHub Releases / Git LFS** reusing `dm-net`, `hmac 0.13.0`, and `sha2 0.11.3`.
5. **DNS-over-HTTPS (`hickory-resolver 0.26.4`) & Cross-Platform NIC Binding with Fail-Closed VPN Kill-Switch** in `dm-platform` + `dm-net`.

## What Changes

- **New 12th acyclic workspace crate `crates/dm-protocols`** (`unsafe_code = "deny"`, `unwrap_used = "deny"`, `MIT OR Apache-2.0`):
  - `metalink`: `roxmltree 0.21.3` (`<= 1 MiB` cap, XXE/Billion-Laughs safe).
  - `torrent`: modular `librqbit-{bencode,buffers,core,peer-protocol,sha1-wrapper}` (`sha1-ring` → `aws-lc-rs`; `dht`/`utp`/`dualstack-sockets` deferred per `RUSTSEC-2026-0543`/`RUSTSEC-2026-0293`), zero `reqwest`, zero `axum-extra`; custom `dm-net` HTTP/HTTPS tracker + BEP-15 UDP + native **BEP-19 WebSeed**.
  - `sftp`: `russh 0.66.2` (`default-features = false`, `aws-lc-rs`) + `russh-sftp 4.0.0`, `known_hosts` + explicit TOFU fingerprint pinning.
  - `ftps`: `suppaftp 13.1.0` (`tokio-rustls-aws-lc-rs`), explicit TLS default + CRLF defense-in-depth.
  - `cloud`: zero-SDK AWS SigV4 (`hmac 0.13.0` + `sha2 0.11.3`), `hf://` resolver (`X-Xet-Hash` / LFS SHA-256), GitHub Releases asset `digest` + Git LFS Batch API.
- **Networking (`crates/dm-net`):** Optional `hickory-resolver 0.26.4` (`https-aws-lc-rs`, `rustls-platform-verifier`, NO `h3-aws-lc-rs`) implementing `dm_core::traits::DnsResolver` with connect-time SSRF parity.
- **OS Boundary (`crates/dm-platform`):** Cross-platform NIC binding (`SO_BINDTODEVICE`, `IP_BOUND_IF`/`IPV6_BOUND_IF`, `IP_UNICAST_IF` big-endian/`IPV6_UNICAST_IF`) and link-down monitor for fail-closed VPN kill-switch.
- **Daemon / IPC / CLI / Desktop:** Additive `/v1` routes for multi-protocol enqueue, host-key TOFU approval, torrent file selection & peer stats, DoH/NIC settings, and zero leaked dependencies into `dm-core`, `dm-cli`, `dm-native-host`, or `ezdl-desktop`.
- **Security & Fuzzing:** Adds threats `T23–T28` and 2 new `cargo-fuzz` targets (`fuzz_metalink_xml`, `fuzz_torrent_bencode`).

## Capabilities

### New Capabilities (Draft)
- `metalink-and-multi-mirror`: RFC 5854 `.meta4` / v3 `.metalink` safe XML parsing and multi-mirror chunk swarming with hash verification.
- `bittorrent-and-webseed`: Modular `reqwest`-free BitTorrent (DHT/uTP deferred) + BEP-15 UDP + native BEP-19 WebSeed over `dm-net` with MOTW and safe paths.
- `sftp-and-ftps-drivers`: Pure-Rust SFTP (strict `known_hosts` / TOFU) and FTPS (explicit TLS default, CRLF guard) backed by `SecretVault`.
- `cloud-and-ai-resolvers`: Zero-SDK AWS SigV4 (S3/R2/GCS), Hugging Face Hub (`hf://`), and GitHub Releases / Git LFS resolvers over `dm-net`.
- `doh-and-vpn-killswitch`: `hickory-resolver` DoH with SSRF parity and cross-platform NIC binding with fail-closed kill-switch.

### Modified Capabilities (Draft)
- `daemon-ipc-and-cli`: Additive `/v1` endpoints & `ezdl` flags for Metalink, magnet/`.torrent`, SFTP/FTPS, `hf://`, S3, DoH, and NIC binding.
- `tauri-desktop-shell`: Minimal UI controls for SFTP TOFU prompt, torrent file picker/stats, and Network (DoH + VPN NIC kill-switch) settings.
- `workspace-and-ci`: 12th acyclic crate `dm-protocols`, 6-target zero-`ring`/`reqwest`/`openssl`/`native-tls` checks, `fuzz-compile` +2 targets (13 total), `< 20 MB` installer gate.

## Impact

- **Binary Size:** Projected `+3.3 – 5.4 MB` (`~15.1 – 17.2 MB` Linux `.deb`/`.rpm`, safely under `< 20 MB`).
- **Research Basis:** [`docs/architecture/11_PHASE_5_MULTI_PROTOCOL_RESEARCH.md`](../../../docs/architecture/11_PHASE_5_MULTI_PROTOCOL_RESEARCH.md).
- **Non-Goals Preserved:** Zero torrent search/indexers (Non-Goal #4), zero DRM bypass, zero telemetry, zero bundled GPL sidecars.
