# Phase 5 Empirical Baseline — Multi-Protocol Drivers, AI/Cloud Resolvers, DoH & VPN Kill-Switch

- **Implementation Commit (`M5.5`):** `a91bca8cad9c5a2982b8a80a76bacf997f3ac4fe`
- **Final Phase 5 Exit Commit (`M5.6` 10/10 hardening, 7 fixes):** `5b3b03c` — CI [`50731738168`](https://github.com/MFayizE/easy-download/actions/runs/50731738168) **`21/21` GREEN** (one `macos-15-intel` runner `index.crates.io` DNS flake re-run); local gates: **264** root workspace tests, **62** desktop Rust, **72** desktop frontend (Vitest), **116** extension; `Cargo.lock` unchanged (0 crates added). The release sizes and RSS below were measured at `a91bca8`/`70e71b0`; the M5.6 delta is Rust-logic only (no new crates), so they remain the exit baseline.
- **CI Run (`ci.yml`):** [`50721778519`](https://github.com/MFayizE/easy-download/actions/runs/50721778519) — **`21/21` GREEN** (zero-ignore `cargo audit --deny warnings` across `509` crate dependencies / `1,667` advisories; `cargo deny`: `advisories ok, bans ok, licenses ok, sources ok`)
- **Live 6-Target Release Dry-Run (`release.yml`, `dry_run=true`):** [`50722696694`](https://github.com/MFayizE/easy-download/actions/runs/50722696694) — **All 6 Tier-1 builds + Extension Zips + `SHA256SUMS` + `latest.json` + Sigstore SLSA Provenance GREEN**
  - Rekor transparency log: `https://search.sigstore.dev?logIndex=4522410954`
  - GitHub attestation: `https://github.com/MFayizE/easy-download/attestations/84392486`

> Unmeasured local host items are explicitly labelled rather than estimated.

---

## 1. Local Windows x64 `dist` Daemon Binary & Idle Memory (`M5.5`)

| Metric | SLO Target | Phase 4 (`50633274041`) | Phase 5 (local) | Delta | Result |
| :--- | :--- | ---: | ---: | ---: | :--- |
| `target/dist/ezdl-daemon.exe` raw size | — (installer `< 20 MB`) | `15,440,896 B` (`15.44 MB`) | **`22,408,704 B`** (`22.41 MB`) | `+6,967,808 B` (`+6.97 MB`) | **OK** |
| Standalone `ezdl-daemon.exe` idle `WorkingSet64` (5 samples, 5 s settle) | `< 25 MB` | `9.99 MB` | **`10.98 MB`** median (`10.98 MB` max) | `+0.99 MB` | **PASS** |
| Standalone `ezdl-daemon.exe` idle `PrivateMemorySize64` | — | `2.42 MB` | **`2.74 MB`** median (`2.79 MB` max) | `+0.32 MB` | **OK** |
| Standalone `ezdl-daemon.exe` idle `WorkingSetPrivate` | — | — | **`1.96 MB`** median (`1.97 MB` max) | — | **OK** |
| Desktop minimized-to-tray combined `WorkingSetPrivate` | `< 40 MB` | `5.90 MB` (`7.46 MB` priv) | *Not re-measured locally in M5.5* | — | Phase 4 ref |

Raw Windows x64 `WorkingSet64` samples (bytes): `10969088,10969088,10977280,10977280,10977280`.
Raw Windows x64 `PrivateMemorySize64` samples (bytes): `2785280,2785280,2740224,2740224,2740224`.

---

## 2. Live 6-Target Desktop Installer Sizes & Phase 4 Delta (`release.yml` [`50722696694`](https://github.com/MFayizE/easy-download/actions/runs/50722696694))

| Platform | Artifact | Phase 4 (`50633274041`) | Phase 5 (`50722696694`) | Delta | Cap | Result |
| :--- | :--- | ---: | ---: | ---: | ---: | :--- |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64-setup.exe` (NSIS) | `7,172,558 B` (`7.17 MB`) | **`9,077,964 B`** (`9.08 MB`) | `+1,905,406 B` (`+1.91 MB`) | `< 20 MB` | **PASS** |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64_en-US.msi` (MSI) | `9,969,664 B` (`9.97 MB`) | **`12,738,560 B`** (`12.74 MB`) | `+2,768,896 B` (`+2.77 MB`) | `< 20 MB` | **PASS** |
| Windows x64 | `easy-download-portable-windows-x86_64.zip` | `10,446,575 B` (`10.45 MB`) | **`13,189,309 B`** (`13.19 MB`) | `+2,742,734 B` (`+2.74 MB`) | — | **OK** |
| Windows ARM64 | `EASY-DOWNLOAD_0.1.0_arm64-setup.exe` (NSIS) | `6,362,962 B` (`6.36 MB`) | **`7,995,476 B`** (`8.00 MB`) | `+1,632,514 B` (`+1.63 MB`) | `< 20 MB` | **PASS** |
| Windows ARM64 | `easy-download-portable-windows-aarch64.zip` | `9,950,331 B` (`9.95 MB`) | **`12,516,318 B`** (`12.52 MB`) | `+2,565,987 B` (`+2.57 MB`) | — | **OK** |
| macOS ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.dmg` | `9,051,173 B` (`9.05 MB`) | **`11,371,017 B`** (`11.37 MB`) | `+2,319,844 B` (`+2.32 MB`) | `< 20 MB` | **PASS** |
| macOS ARM64 | `easy-download-portable-macos-aarch64.tar.gz` | `9,974,780 B` (`9.97 MB`) | **`12,346,014 B`** (`12.35 MB`) | `+2,371,234 B` (`+2.37 MB`) | — | **OK** |
| macOS x64 | `EASY-DOWNLOAD_0.1.0_x64.dmg` | `9,792,183 B` (`9.79 MB`) | **`12,341,778 B`** (`12.34 MB`) | `+2,549,595 B` (`+2.55 MB`) | `< 20 MB` | **PASS** |
| macOS x64 | `easy-download-portable-macos-x86_64.tar.gz` | `10,804,217 B` (`10.80 MB`) | **`13,416,483 B`** (`13.42 MB`) | `+2,612,266 B` (`+2.61 MB`) | — | **OK** |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.deb` | `11,838,290 B` (`11.84 MB`) | **`14,513,954 B`** (`14.51 MB`) | `+2,675,664 B` (`+2.68 MB`) | `< 20 MB` | **PASS** |
| Linux x64 | `EASY-DOWNLOAD-0.1.0-1.x86_64.rpm` | `11,845,832 B` (`11.85 MB`) | **`14,521,337 B`** (`14.52 MB`) | `+2,675,505 B` (`+2.68 MB`) | `< 20 MB` | **PASS** |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.AppImage` | `89,434,616 B` (`89.43 MB`) | **`91,806,200 B`** (`91.81 MB`) | `+2,371,584 B` (`+2.37 MB`) | `< 120 MB` | **PASS** |
| Linux x64 | `easy-download-portable-linux-x86_64.tar.gz` | `12,528,939 B` (`12.53 MB`) | **`15,193,745 B`** (`15.19 MB`) | `+2,664,806 B` (`+2.66 MB`) | — | **OK** |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_arm64.deb` | `11,314,494 B` (`11.31 MB`) | **`13,882,426 B`** (`13.88 MB`) | `+2,567,932 B` (`+2.57 MB`) | `< 20 MB` | **PASS** |
| Linux ARM64 | `EASY-DOWNLOAD-0.1.0-1.aarch64.rpm` | `11,318,962 B` (`11.32 MB`) | **`13,888,493 B`** (`13.89 MB`) | `+2,569,531 B` (`+2.57 MB`) | `< 20 MB` | **PASS** |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.AppImage` | `87,091,720 B` (`87.09 MB`) | **`89,356,808 B`** (`89.36 MB`) | `+2,265,088 B` (`+2.27 MB`) | `< 120 MB` | **PASS** |
| Linux ARM64 | `easy-download-portable-linux-aarch64.tar.gz` | `11,812,660 B` (`11.81 MB`) | **`14,329,270 B`** (`14.33 MB`) | `+2,516,610 B` (`+2.52 MB`) | — | **OK** |

- **`OD-5.6` Ruling Evaluation:** Largest native installer is Linux x64 `.rpm` at **`14.52 MB`** (`5.48 MB` headroom below `20.00 MB`, well below the `18.5 MB` trigger threshold). All `dm-protocols` drivers stay compiled in by default with **no** Cargo feature-gating required.

---

## 3. Verification Gates (`M5.5`)

| Gate | Result |
| :--- | :--- |
| Root workspace (`cargo fmt --check`, `clippy --all-targets -- -D warnings`, `cargo test --workspace --locked -j 1`) | **`250 passed; 0 failed; 0 ignored`** |
| Consolidated Phase 5 daemon E2E (`dm-daemon --test m55_phase5_exit`) | **`1 passed; 0 failed`** (`1.66 s`) |
| Desktop Rust (`fmt --check`, `clippy --all-targets -- -D warnings`, `cargo test --locked -j 1`) | **`62 passed; 0 failed; 0 ignored`** (`49` unit + `4` `secret_leak` + `9` `supervisor`) |
| Desktop Frontend (`svelte-check`, `eslint`, `vitest`, `vite build`, `size`, `security:tauri`) | **PASS** — `0/0` diagnostics, **`64/64` Vitest**, JS gzip **`77,706 B`** (`<= 120,000 B`), CSS gzip **`8,514 B`** (`<= 20,000 B`) |
| Browser Extension (`vitest`, `check-extension-security.mjs`, Chromium + Firefox E2E) | **PASS** — **`116/116` Vitest**, `R-1..R-14` clean, CI E2E green |
| 6-Target zero-banned / single-`h3 v0.0.9` / leak gate (root + `ezdl-desktop`) | **PASS** — `0` matches for `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`, `zstd-sys`, `liblzma-sys`; `0` Phase 5 leaks into `dm-core`/`dm-cli`/`dm-native-host`/`ezdl-desktop` |
| Root `cargo audit --deny warnings` (CI `50721778519`, job `156515461335`) | **PASS** — zero-ignore across `509` crate dependencies (`1,667` advisories loaded) |
| `cargo deny check advisories licenses bans sources` (CI `50721778519`) | **PASS** — `advisories ok, bans ok, licenses ok, sources ok` |
| `openspec validate --all --strict` | **`21 passed, 0 failed (21 items)`** |
| `drop-basket.json` capability | Untouched (`7` minimal permissions) |
| `cargo-fuzz` targets (`13` total, incl. `fuzz_metalink_xml`, `fuzz_torrent_bencode`) | Verified compiling in CI `Fuzz Targets Build Check` (`50721778519`) |

---

## 4. Consolidated Security Exit Suite (`crates/dm-daemon/tests/m55_phase5_exit.rs`)

Exercises a real `ezdl-daemon` subprocess (`--portable <tmp_dir>`) over OS-secured IPC:
1. `GET /v1/network/interfaces` returns live OS interfaces; `PUT /v1/network/settings` rejects plaintext `http://` DoH and loopback bootstrap IPs.
2. All 11 write-only vault kinds (`virustotal_api_key`, `webhook`, `archive_password`, `s3_access_key`, `s3_secret_key`, `hf_token`, `github_token`, `ssh_private_key`, `ssh_passphrase`, `sftp_password`, `ftp_password`): `POST` succeeds, `GET -> 405 Method Not Allowed`, `DELETE` succeeds, `memory_only == true` in Portable Mode, and zero plaintext sentinel bytes appear in SQLite DB/WAL/SHM.
3. `POST /v1/sftp/approve-host-key` pins atomically into Portable `known_hosts` (zero host `~/.ssh` touched) and rejects overwriting an existing pin with a different key (`409`).
4. `POST /v1/protocols/metalink` rejects XXE / DTD entity expansion and completes a valid inline RFC 5854 Metalink download against a local loopback mock HTTP server.
5. `POST /v1/protocols/torrent` rejects hostile path-slip `.torrent`.
6. Fail-closed VPN kill-switch (`bind_interface = "ezdl-nonexistent-tun99"`, `vpn_kill_switch = true`) stops outbound HTTP with `ErrorCode::VpnKillSwitchTriggered` and **0 packets** reaching the loopback listener.

Plus Part A regression coverage:
- `dm-protocols::sftp_ftps_cloud`: S3 SigV4 canonical query preserves literal `+` as `%2B`; HF Hub preserves `Authorization: Bearer` on direct same-origin `200 OK` (and strips on `301/302/303/307/308`); FTPS passive NAT workaround redirects hostile `227 PASV` `169.254.169.254` back to control peer and fails closed under VPN kill-switch; `decode_base64_std` rejects mid-stream `=` padding.
- `dm-platform::net`: 8-byte-aligned `Vec<u64>` buffer + `ERROR_NO_DATA` on Windows `GetAdaptersAddresses`; Linux `IFNAMSIZ`/empty reject; `idx != 0` guard; Unix `IFF_UP | IFF_RUNNING` (verified green across all 6 Tier-1 CI targets).
- `dm-net::dns`: bootstrap IP SSRF rejection (`validate_ip(ip, false)`), custom `:port` DoH support, `enforce_binding_policy` before resolve, and `BoundTokioRuntimeProvider` binding DoH TCP sockets via `dial_tcp_tuned`.
- `apps/desktop/src-tauri`: `#[serde(deny_unknown_fields)]` and strict boundary validation on Phase 5 args; static non-echoing `validate_vault_kind` error; `m54_all_11_vault_kinds_and_phase5_dtos_never_leak_secrets`.

---

## 5. Honest Deferred Items (Post-Phase 5)

- **`librqbit-utp 0.7.0`** — intentionally deferred (`RUSTSEC-2026-0293`, `ringbuf 0.4.8` double-free); `utp_enabled` fails closed `false`.
- **`librqbit-dht 9.1.0`** — intentionally deferred (`RUSTSEC-2026-0543`, unmaintained `chrono 0.4.46`); `dht_enabled` fails closed `false`.
- **`librqbit-dualstack-sockets 0.7.0`** — pruned as unused once `dht`/`utp` were deferred.
- **Raw magnet BEP-9 peer discovery without HTTP/UDP trackers** — depends on DHT (`librqbit-dht`); tracker-backed magnets and `.torrent` files + BEP-19 WebSeeds are fully supported.
- **Native Hugging Face Xet CAS xorb chunk reconstruction** — deferred per `OD-5.3`; LFS-compatible 302 CDN route with `X-Linked-Etag` SHA-256 verification ships now.
- **Desktop minimized-to-tray combined `WorkingSetPrivate` re-measurement** — not re-run locally in M5.5 (Phase 4 reference `5.90 MB` / `7.46 MB` priv; Phase 5 standalone `dist` daemon `WorkingSet64` grew `+0.99 MB`).
- **Long-duration local `cargo-fuzz` campaigns** — not run on this Windows host (no `nightly`/`cargo-fuzz` installed locally; all `13` fuzz targets verified compiling in CI).
