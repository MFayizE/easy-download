# Design: Phase 5 — Multi-Protocol Drivers, AI/Cloud Resolvers, DoH & VPN Kill-Switch

> **Gate 2 Status:** **LOCKED (`ADR-022`–`ADR-026` `ACCEPTED`, `OD-5.1`–`OD-5.6` resolved).** Zero `Cargo.toml` edits or Phase 5 code until Architect approves Gate 2.

## 1. Crate Graph & Strict Thin-Client Boundaries

```
dm-protocol (zero I/O)
    ▲
dm-platform (+ NIC binding, interface enumeration, link-state monitor)
    ▲
dm-core (unchanged purity: ProtocolDriver, DnsResolver, SafeDestPath)
    ▲
dm-net (+ optional hickory-resolver 0.26.4 DoH, NIC-bound connector)
    ▲
dm-storage / dm-db / dm-postproc (MOTW helper reused for torrent files)
    ▲
dm-protocols  [NEW 12th acyclic crate, unsafe_code="deny", unwrap_used="deny"]
  ├── metalink   (roxmltree 0.21.3)
  ├── torrent    (librqbit-{bencode,buffers,core,peer-protocol,sha1-wrapper}; dht / utp / dualstack-sockets DEFERRED, see ADR-022)
  ├── sftp       (russh 0.66.2 + russh-sftp 4.0.0)
  ├── ftps       (suppaftp 13.1.0, tokio-rustls-aws-lc-rs)
  └── cloud      (SigV4 via existing hmac 0.13.0 + sha2 0.11.3, HF Hub, GitHub/LFS)
    ▲
dm-daemon (composition root)
```

**Hard CI Boundary Invariants (all 6 Tier-1 targets):**
- `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` MUST contain **0** matches for `dm-protocols`, `librqbit-*`, `russh`, `suppaftp`, `roxmltree`, or `hickory-resolver`.
- Root workspace and desktop lockfiles MUST maintain **0** matches for `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, and `axum-extra` on all 6 Tier-1 targets.
- `apps/desktop/src-tauri/capabilities/drop-basket.json` remains **strictly untouched at 7 minimal permissions**.

## 2. Locked Decisions & Accepted ADRs (`ADR-022`–`ADR-026`, `OD-5.1`–`OD-5.6`)

- **`ADR-022` (`ACCEPTED` — `OD-5.1` Option A, `OD-5.4`, `OD-5.6`):** Modular `librqbit-*` sub-crates (`librqbit-bencode`, `librqbit-buffers`, `librqbit-core`, `librqbit-peer-protocol`, `librqbit-sha1-wrapper` [`sha1-ring` → `aws-lc-rs`]) + `dm-net` HTTP/HTTPS trackers + BEP-15 UDP + native **BEP-19 WebSeed** (zero `reqwest`, zero `ring`, zero `axum-extra`). *M5.2 supply-chain deferral:* `librqbit-utp 0.7.0` (`RUSTSEC-2026-0293` `ringbuf 0.4.8` double-free), `librqbit-dht 9.1.0` (`RUSTSEC-2026-0543` unmaintained `chrono 0.4.46`), and `librqbit-dualstack-sockets 0.7.0` are intentionally deferred (with `dht_enabled`/`utp_enabled` fail-closed `false`) to preserve zero-ignore `cargo audit --deny warnings`.
  - Hard bounds: `.torrent` & BEP-9 `ut_metadata` `<= 16 MiB`; max files `<= 50,000`; raw `info` dict SHA-1/SHA-256 strictly verified against magnet `xt=` hash before accepting metadata.
  - Partial `selected_files` boundary isolation: shared boundary-piece bytes belonging to unselected neighbor files are written strictly to a hidden pad file inside `.edpart` staging and deleted upon completion (unselected neighbor files are never exposed).
  - BEP-19 WebSeed URL construction: percent-encode each sanitized path segment cleanly before joining onto `url-list`, routing through `dm-net` SSRF + manual redirects; apply OS MOTW unconditionally to EVERY completed selected torrent file.
  - Default stop-seeding (`seed_ratio = 0.0`) after completion with opt-in config; strictly enforce **BEP-27** (`info.private == Some(1)` unconditionally disables **DHT, PEX, and LSD**).
  - All `dm-protocols` drivers compiled in by default (`OD-5.6`); gate behind Cargo features only if live `M5.5` `release.yml` brings Linux `.deb`/`.rpm` within `< 1.5 MB` of `20 MB`.
- **`ADR-023` (`ACCEPTED` — `OD-5.2`):** Pure-Rust **`russh 0.66.2`** (`default-features = false`, `["flate2", "aws-lc-rs", "cipher-aes-ctr", "cipher-aes-gcm", "kex-ecdh", "kex-mlkem", "key-ecdsa", "key-encryption", "key-rsa"]` — `ssh-ed25519` and `chacha20-poly1305` always-on, zero `ring`/`3des`/`des`/`dsa`) + **`russh-sftp 4.0.0`**, and **`suppaftp 13.1.0`** (`default-features = false, features = ["tokio-rustls-aws-lc-rs"]`).
  - `known_hosts` hygiene: Standard Mode reads `~/.ssh/known_hosts` **read-only** and writes user-approved TOFU pins atomically (`0600` Unix) ONLY to `<app_data>/config/known_hosts`; Portable Mode uses ONLY `<portable_root>/data/config/known_hosts` (zero host `~/.ssh` access!).
  - Plaintext `ftp://` refused by default; requires explicit per-download `allow_plaintext_ftp: true` opt-in. Wrapper rejects `\r`, `\n`, `\0` in all FTP arguments.
- **`ADR-024` (`ACCEPTED`):** **`roxmltree 0.21.3`** for bounded (`<= 1 MiB`) Metalink XML v4 (RFC 5854) & v3 parsing (inherent XXE immunity & Billion Laughs caps).
- **`ADR-025` (`ACCEPTED` — `OD-5.3`):** Zero-SDK cloud & AI resolvers over `dm-net`: AWS SigV4 via existing `hmac 0.13.0` + `sha2 0.11.3` (`allow_private_network = false` default on custom S3/R2/GCS endpoints, stripping `Authorization`/`x-amz-security-token` on cross-origin redirects), Hugging Face Hub (`hf://`) LFS-compatible 302 CDN route with `X-Linked-Etag` SHA-256 verification (native Xet CAS xorb reconstruction deferred), and GitHub Releases (`digest: "sha256:..."`) + Git LFS Batch API.
- **`ADR-026` (`ACCEPTED` — `OD-5.5`):** **`hickory-resolver 0.26.4`** (`default-features = false, features = ["tokio", "system-config", "https-aws-lc-rs", "rustls-platform-verifier"]`; NO `h3-aws-lc-rs` to avoid duplicate `h3 ^0.0.8`) implementing `dm_core::traits::DnsResolver` with connect-time SSRF parity.
  - Cross-platform NIC binding in `dm-platform`: Linux `SO_BINDTODEVICE` (fail closed on unprivileged `EPERM` with `CAP_NET_RAW` / local-IP guidance — `OD-5.5`), macOS `IP_BOUND_IF`/`IPV6_BOUND_IF` (host byte order), Windows **`IP_UNICAST_IF` network byte order (`ifindex.to_be()`)** vs **`IPV6_UNICAST_IF` host byte order (`ifindex`)** (MSDN WinSock2, unit-tested on Windows in `M5.4`).
  - **Fail-closed UDP kill-switch parity (`T28`), as shipped:** While `vpn_kill_switch == true` and `bind_interface` is set, no unbound UDP socket is ever opened: BEP-15 UDP trackers are skipped (no pre-bound UDP socket hook), DHT/uTP are not compiled in (deferred, `dht_enabled`/`utp_enabled` hard `false`), and UDP DNS for DoH bootstrap is refused. Every TCP dial (peers, WebSeeds, HTTP trackers, DoH, SFTP/FTPS control **and** passive data channels) binds the configured NIC (`bind_interface` is an OS interface name **or** a local IP literal, parsed by `NetworkInterface::from_setting`). The kill-switch is re-checked before each dial, every `1 s` by a daemon watcher (off the async workers) and at most every `1 s` inside a running torrent.

## 3. Threat Model Extension (`T23–T28`) & Fuzz Targets

| ID | Threat | Mitigation | Verification |
| :--- | :--- | :--- | :--- |
| **T23** | Metalink XXE / Billion Laughs / mirror hash poisoning | `<= 1 MiB` cap, `roxmltree` (no external entities), per-piece + full-file hash verification, per-mirror SSRF/redirect checks | `fuzz_metalink_xml` + poisoned-mirror unit test |
| **T24** | Torrent path traversal / reserved names / ADS / partial-file leak / missing MOTW | Reuse `SafeDestPath` + `sanitize_member_path`; BEP-9 `<= 16 MiB` + `<= 50k` files + `xt=` hash check; unselected boundary bytes isolated in hidden `.edpart` pad file; **unconditional OS MOTW on every completed selected torrent file** | `fuzz_torrent_bencode` + hostile multi-file `.torrent` & partial selection tests |
| **T25** | Torrent tracker / WebSeed SSRF & LAN peer leak | HTTP/HTTPS trackers & percent-encoded BEP-19 WebSeeds route through `dm-net` SSRF guard; BEP-27 disables DHT/PEX/LSD on private torrents; **zero search/indexers** | Loopback tracker/WebSeed SSRF & BEP-27 tests |
| **T26** | SFTP host-key MITM & FTPS downgrade / CRLF injection | App-owned `known_hosts` (read-only `~/.ssh/known_hosts` in Standard; zero host `~/.ssh` in Portable) + explicit TOFU pin (changed key fails hard); FTPS explicit TLS default; `\r\n\0` rejected + `SecretVault` | Changed-host-key, Portable isolation, plaintext-FTP-refusal & CRLF tests |
| **T27** | AWS SigV4 / HF token / GitHub PAT leakage | 3-layer synced `SecretVault` allowlist (`Redacted<String>`, RAM-only Portable Mode); `allow_private_network = false` on custom S3 endpoints; auth/`x-amz-security-token` stripped on cross-origin 302 redirects | Secret-scan + cross-origin redirect strip test |
| **T28** | DoH DNS-rebinding & VPN kill-switch TCP/UDP leak | Connect-time IP deny-list runs on DoH `SocketAddr`s; NIC bind before `connect()`/`send_to()`; DHT/uTP auto-disabled fail-closed if pre-bound socket hook unavailable; link-down monitor aborts immediately (`ErrorCode::VpnKillSwitchTriggered`) | Rebinding mock + interface-drop TCP/UDP kill-switch tests |

**New `cargo-fuzz` Targets (11 → 13 total in CI `fuzz-compile`):**
- `fuzz/fuzz_targets/fuzz_metalink_xml.rs`
- `fuzz/fuzz_targets/fuzz_torrent_bencode.rs`

## 4. Additive `/v1` IPC, 3-Layer Vault Allowlist & UI Surface

- **Additive Routes:**
  - `POST /v1/protocols/metalink`, `POST /v1/protocols/torrent`
  - `POST /v1/sftp/approve-host-key`
  - `GET/PUT /v1/network/settings`, `GET /v1/network/interfaces`
- **URI Schemes:** `magnet:` (parsed and validated; the daemon answers `409` until BEP-9 peer metadata fetch ships — enqueue the `.torrent` file instead), `sftp://`, `ftps://`, `ftp://` (opt-in only), `s3://`, `hf://`, `gh://`.
- **3-Layer Synced Vault Allowlist (`dm-daemon`, `dm-ipc/src/client.rs`, `apps/desktop/src-tauri/src/commands.rs`):**
  - Existing: `virustotal_api_key`, `webhook`, `archive_password`
  - New (8): `s3_access_key`, `s3_secret_key`, `hf_token`, `github_token`, `ssh_private_key`, `ssh_passphrase`, `sftp_password`, `ftp_password` (strictly write-only `/v1/vault/{kind}`).
- **Desktop UI (as shipped):** Settings → `NetworkProtocolsTab` (DoH mode/endpoint, NIC **and local-IP** kill-switch target dropdown that keeps an armed-but-offline target visible as `[OFFLINE / NOT FOUND]`, the 8 write-only protocol vault secrets, and an SFTP TOFU host-key pin form) plus `AddUrlDialog` multi-scheme support (`http(s)`, `sftp`, `ftps`, `ftp`, `s3`, `hf`, `gh`). Torrents and Metalinks are enqueued through the CLI/IPC (`ezdl add --torrent/--metalink`); there is no torrent file-selection or peer drawer yet. `drop-basket.json` remains untouched (7 permissions).

## 5. Phased Milestones (`M5.1`–`M5.5`)

- **`M5.1`:** `crates/dm-protocols` scaffold + `ci.yml` 6-target boundary gates + `roxmltree` Metalink + multi-mirror swarming + `fuzz_metalink_xml`.
- **`M5.2`:** Modular `librqbit-*` BitTorrent (DHT/uTP deferred) + `dm-net` HTTP/HTTPS tracker + BEP-15 UDP + native BEP-19 WebSeed + partial pad isolation + BEP-27 + MOTW + `fuzz_torrent_bencode`.
- **`M5.3`:** `russh` + `russh-sftp` (app-owned `known_hosts` / TOFU) + `suppaftp` (FTPS TLS default + CRLF guard) + zero-SDK S3 SigV4 / HF Hub / GitHub Releases & LFS.
- **`M5.4`:** `hickory-resolver` DoH in `dm-net` + cross-platform NIC binding (`IP_UNICAST_IF` BE vs `IPV6_UNICAST_IF` host order) & fail-closed VPN kill-switch (incl. UDP parity) in `dm-platform` + 3-layer vault allowlist + additive `/v1` IPC, CLI & minimal Desktop UI.
- **`M5.5`:** Consolidated Phase 5 security/chaos exit suite, live 6-target `release.yml` (`dry_run=true`) size check, `phase-5-multi-protocol-baseline.md`, `openspec-verify-change`, `audit_phase5_exit.txt`.
