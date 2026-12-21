# Tasks: Phase 5 — Multi-Protocol Drivers, AI/Cloud Resolvers, DoH & VPN Kill-Switch

> **Gate 2 Status:** Locked (`ADR-022`–`ADR-026` `ACCEPTED`, `OD-5.1`–`OD-5.6` resolved). **Do NOT start `M5.1` until Architect signs off Gate 2.**

## M5.1 — `dm-protocols` Scaffold, CI Boundary Gates & Metalink / Multi-Mirror

- [x] `1.1` Create 12th acyclic workspace crate `crates/dm-protocols` (`unsafe_code = "deny"`, `unwrap_used = "deny"`, `MIT OR Apache-2.0`) with locked `roxmltree 0.21.3` and `dm-protocols` boundary checks added to `.github/workflows/ci.yml` (`dm-core`, `dm-cli`, `dm-native-host`, `ezdl-desktop` strictly free of Phase 5 protocol crates; root/desktop free of `ring`/`reqwest`/`openssl`/`native-tls`/`ssh2`/`axum-extra` across all 6 Tier-1 targets).
- [x] `1.2` Implement `dm-protocols::metalink` (`<= 1 MiB` input cap, RFC 5854 `.meta4` & v3 `.metalink` parsing via `roxmltree 0.21.3`, normalized `http`/`https` mirror priority list, piece/full-file hash extraction).
- [x] `1.3` Implement multi-mirror swarming coordinator over `dm-net` (per-mirror SSRF/redirect/proxy/NIC enforcement, piece-hash verification, poisoned-mirror demotion/recovery) + unit/integration tests + `fuzz/fuzz_targets/fuzz_metalink_xml.rs` compiling in CI.

## M5.2 — Modular BitTorrent, Native BEP-19 WebSeed, Pad Isolation & BEP-27

- [x] `2.1` Add modular `librqbit-*` sub-crates (`librqbit-bencode`, `librqbit-buffers`, `librqbit-core`, `librqbit-peer-protocol`, `librqbit-sha1-wrapper` with `default-features = false, features = ["sha1-ring"]` → `aws-lc-rs`); verify immediately with `cargo tree --target <tier1> -i ring` and `-i reqwest` across all 6 Tier-1 targets (`0` matches). **Deferred/pruned:** `librqbit-dht` (`RUSTSEC-2026-0543`, unmaintained `chrono`), `librqbit-utp` (`RUSTSEC-2026-0293`, `ringbuf` double-free) and `librqbit-dualstack-sockets` are NOT dependencies; `dht_enabled`/`utp_enabled` are hard `false` with recorded reasons, keeping `cargo audit --deny warnings` ignore-free.
- [x] `2.2` Implement `dm-protocols::torrent` metadata & security guards: `.torrent` / BEP-9 `ut_metadata` `<= 16 MiB`, max `<= 50,000` files, raw `info` hash match against magnet `xt=`, `SafeDestPath` + ADS (`:`) / reserved-name / `..` sanitization, partial `selected_files` boundary pad file inside `.edpart` staging (deleted on completion), and unconditional OS MOTW on every completed selected file.
- [x] `2.3` Implement `dm-net` HTTP/HTTPS tracker client, BEP-15 UDP tracker client, native **BEP-19 WebSeed** (percent-encoded path segments, piece-aligned `Range` requests via `dm-net` SSRF + manual redirects), BEP-27 (`info.private == Some(1)` disables DHT/PEX/LSD), and default `seed_ratio = 0.0` stop-seeding.
- [x] `2.4` Add local mock tracker/peer/WebSeed tests (incl. SSRF refusal, hostile multi-file `.torrent`, partial-selection pad isolation, MOTW check, BEP-27) + `fuzz/fuzz_targets/fuzz_torrent_bencode.rs` compiling in CI (13 total targets).

## M5.3 — Pure-Rust SFTP, FTPS & Zero-SDK Cloud / AI Resolvers

- [x] `3.1` Implement `dm-protocols::sftp` using `russh 0.66.2` (`default-features = false`, `["flate2", "aws-lc-rs", "cipher-aes-ctr", "cipher-aes-gcm", "kex-ecdh", "kex-mlkem", "key-ecdsa", "key-encryption", "key-rsa"]`) + `russh-sftp 4.0.0`, app-owned `known_hosts` (read-only `~/.ssh/known_hosts` in Standard; zero host `~/.ssh` in Portable), explicit TOFU SHA-256 fingerprint pin (`0600` Unix), and fail-hard changed-key MITM error.
- [x] `3.2` Implement `dm-protocols::ftps` using `suppaftp 13.1.0` (`default-features = false, features = ["tokio-rustls-aws-lc-rs"]`), enforcing implicit/explicit TLS by default (plaintext `ftp://` refused unless `allow_plaintext_ftp: true`) and rejecting `\r`, `\n`, `\0` in all FTP command arguments.
- [x] `3.3` Implement zero-SDK `dm-protocols::cloud`: AWS SigV4 (`hmac 0.13.0` + `sha2 0.11.3` over `dm-net`, `allow_private_network = false` default, cross-origin auth/`x-amz-security-token` stripping), Hugging Face Hub (`hf://` non-redirecting resolve, `X-Linked-Etag` SHA-256, `X-Xet-Hash`, unauthenticated CDN 302), and GitHub Releases (`digest: "sha256:..."`) + Git LFS Batch API.
- [x] `3.4` Add unit/mock-server tests covering AWS SigV4 official test vectors, cross-origin redirect stripping, HF token isolation, GitHub digest verification, SFTP unknown/changed host key & Portable `known_hosts` isolation, plaintext FTP refusal, and CRLF rejection.

## M5.4 — DoH (`hickory-resolver`), NIC Binding, VPN Kill-Switch, IPC & UI

- [x] `4.1` Add optional `hickory-resolver 0.26.4` (`default-features = false, features = ["tokio", "system-config", "https-aws-lc-rs", "rustls-platform-verifier"]`; NO `h3-aws-lc-rs`) implementing `dm_core::traits::DnsResolver` in `dm-net`, enforcing connect-time SSRF checks on all DoH-resolved `SocketAddr`s and IP-literal bootstrap endpoints.
- [x] `4.2` Implement cross-platform NIC binding & link-state monitor in `dm-platform` (`SO_BINDTODEVICE` Linux fail-closed on `EPERM`; `IP_BOUND_IF`/`IPV6_BOUND_IF` macOS; Windows `IP_UNICAST_IF` big-endian `ifindex.to_be()` vs `IPV6_UNICAST_IF` host-order `ifindex` with Windows unit tests) and wire fail-closed TCP + UDP VPN kill-switch (`ErrorCode::VpnKillSwitchTriggered`; DHT/uTP hard-disabled and `udp://` trackers skipped while the kill-switch is armed).
- [x] `4.3` Wire additive `/v1` IPC routes (`POST /v1/protocols/metalink`, `POST /v1/protocols/torrent`, `POST /v1/sftp/approve-host-key`, `GET/PUT /v1/network/settings`, `GET /v1/network/interfaces`; the planned `/v1/downloads/{id}/peers` is **not implemented**), sync all 8 new write-only vault kinds across `dm-daemon`, `dm-ipc/src/client.rs`, and `apps/desktop/src-tauri/src/commands.rs`, and add thin `ezdl` CLI subcommands.
- [x] `4.4` Add minimal Desktop UI: `NetworkProtocolsTab` (DoH mode/endpoint, NIC **and local-IP** kill-switch target with an `[OFFLINE / NOT FOUND]` entry for an armed-but-down adapter, the 8 write-only protocol vault secrets, SFTP TOFU host-key pin form) and `AddUrlDialog` multi-scheme support (`http(s)`, `sftp`, `ftps`, `ftp`, `s3`, `hf`, `gh`); torrent file-selection / peer drawer is **not implemented** (CLI/IPC only); keep `drop-basket.json` untouched (7 permissions) and Desktop JS/CSS gzip within budget.

## M5.5 — Security Exit Suite, 6-Target Release Size Check & Phase 5 Exit

- [x] `5.1` Execute consolidated Phase 5 security/chaos exit suite (Metalink XXE/poisoned mirror, torrent path-slip/ADS/partial-pad/MOTW/BEP-27/SSRF, SFTP MITM & Portable isolation, FTPS downgrade/CRLF, SigV4/HF/GH secret hygiene, DoH DNS-rebinding block, VPN kill-switch interface-drop zero-leak TCP/UDP check).
- [x] `5.2` Verify `21/21` `ci.yml` GREEN (13 fuzz targets compile, 6-target zero-`ring`/`reqwest`/`openssl`/`native-tls`/`ssh2`/`axum-extra`, Desktop/Extension E2E) and run live 6-target `release.yml` (`dry_run=true`) confirming ALL 6 native installers remain `< 20 MB` (evaluating `OD-5.6` feature-gating only if Linux `.deb`/`.rpm` is within `< 1.5 MB` of `20 MB`).
- [x] `5.3` Publish `docs/benchmarks/phase-5-multi-protocol-baseline.md`, sync `README.md`, `07_SECURITY_THREAT_MODEL.md` (`T23–T28`), and `09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md`, run `openspec-verify-change`, export `audit_phase5_exit.txt`, and wait for Architect Phase 5 Exit Sign-Off.

## M5.6 — Phase 5 Final 10/10 Hardening (7 audit fixes)

- [x] `6.1` Replace the hardcoded S3 SigV4 date with a real UTC wall-clock `format_amz_date_utc(SystemTime)` (Hinnant `civil_from_days`, zero crates) + epoch / `2000-02-29` / `2024-02-29` / `2100-03-01` / `2026-12-21T03:45:09Z` tests.
- [x] `6.2` Register Metalink, BitTorrent and direct SFTP/FTPS/FTP tasks in `DownloadManager.running` (`start_protocol_job`) so `pause`, `pause_all`, `cancel`, `delete`, kill-switch and shutdown reach them; run `check_kill_switch()` in `spawn_blocking`; integration tests prove kill-switch and `cancel` stop an in-flight Metalink (`m55_phase5_exit.rs`).
- [x] `6.3` Validate `sftp://`/`ftps://`/`ftp://` URLs (`parse_sftp_url` / `parse_ftp_url`) before the SQLite insert; persist only `sanitized_origin_uri()` + validated file name; negative test proves `SUPERSECRET` never reaches the DB/WAL/SHM.
- [x] `6.4` Propagate provider SHA-256 (`hf://` `X-Linked-Etag`, `gh://` `digest`) into `expected_checksum` via `apply_resolved_cloud_target`; `resolve_cloud_uri` now returns `ResolvedCloudTarget`.
- [x] `6.5` Strict base64 (mid-stream `=` rejected, `24 MiB` cap), `seed_ratio` / `bind_interface` / inline-Metalink-size validation in the daemon; multi-file Metalink completes once with aggregated `total_bytes`.
- [x] `6.6` Dual-stack fallback (`dial_first_available`) for SFTP/FTPS, `NetworkInterface::from_setting` shared by HTTP/SFTP/FTPS/BitTorrent, in-flight torrent kill-switch re-check, and a regression test that the DoH resolver shares the transport's live binding policy (`transport.rs` verified: no detached `RwLock`).
- [x] `6.7` `NetworkProtocolsTab` lists interface IPs and keeps an offline armed target; sync `tasks.md` and `specs/*` with shipped code (zero drift); `openspec validate --all --strict` + `openspec-verify-change`.
