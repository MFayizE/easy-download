# Phase 5 Empirical Baseline — Multi-Protocol Drivers, AI/Cloud Resolvers, DoH & VPN Kill-Switch

- **CI Run (`ci.yml`):** *Pending push & verification*
- **Live 6-Target Release Dry-Run (`release.yml`, `dry_run=true`):** *Pending dispatch*

> Unmeasured local host items and pending CI artifacts are explicitly labelled rather than estimated.

---

## 1. Local Windows x64 `dist` Daemon Binary & Idle Memory (`M5.5`)

| Metric | SLO Target | Phase 4 (`50633274041`) | Phase 5 (local) | Delta | Result |
| :--- | :--- | ---: | ---: | ---: | :--- |
| `target/dist/ezdl-daemon.exe` raw size | — (installer `< 20 MB`) | `15,440,896 B` (`15.44 MB`) | **`22,408,704 B`** (`22.41 MB`) | `+6,967,808 B` (`+6.97 MB`) | Tracked in `release.yml` |
| Standalone `ezdl-daemon.exe` idle `WorkingSet64` (5 samples, 5 s settle) | `< 25 MB` | `9.99 MB` | **`10.98 MB`** median (`10.98 MB` max) | `+0.99 MB` | **PASS** |
| Standalone `ezdl-daemon.exe` idle `PrivateMemorySize64` | — | `2.42 MB` | **`2.74 MB`** median (`2.79 MB` max) | `+0.32 MB` | **OK** |
| Standalone `ezdl-daemon.exe` idle `WorkingSetPrivate` | — | — | **`1.96 MB`** median (`1.97 MB` max) | — | **OK** |
| Desktop minimized-to-tray combined `WorkingSetPrivate` | `< 40 MB` | `5.90 MB` (`7.46 MB` priv) | *Not re-measured locally in M5.5* | — | Phase 4 ref |

Raw Windows x64 `WorkingSet64` samples (bytes): `10969088,10969088,10977280,10977280,10977280`.
Raw Windows x64 `PrivateMemorySize64` samples (bytes): `2785280,2785280,2740224,2740224,2740224`.

---

## 2. Live 6-Target Desktop Installer Sizes & Phase 4 Delta (`release.yml`, `dry_run=true`)

*Pending live `release.yml` dispatch (`OD-5.6`: evaluate Cargo feature-gating only if Linux `.deb`/`.rpm` is within `< 1.5 MB` of `20 MB`).*

---

## 3. Local Verification Gates (`M5.5`)

| Gate | Result |
| :--- | :--- |
| Root workspace (`cargo fmt --check`, `clippy --all-targets -- -D warnings`, `cargo test --workspace --locked -j 1`) | **`250 passed; 0 failed; 0 ignored`** |
| Consolidated Phase 5 daemon E2E (`dm-daemon --test m55_phase5_exit`) | **`1 passed; 0 failed`** (`1.66 s`) |
| Desktop Rust (`fmt --check`, `clippy --all-targets -- -D warnings`, `cargo test --locked -j 1`) | **`62 passed; 0 failed; 0 ignored`** (`49` unit + `4` `secret_leak` + `9` `supervisor`) |
| Desktop Frontend (`svelte-check`, `eslint`, `vitest`, `vite build`, `size`, `security:tauri`) | **PASS** — `0/0` diagnostics, **`64/64` Vitest**, JS gzip **`77,706 B`** (`<= 120,000 B`), CSS gzip **`8,514 B`** (`<= 20,000 B`) |
| Browser Extension (`vitest`, `check-extension-security.mjs`) | **PASS** — **`116/116` Vitest**, `R-1..R-14` clean |
| 6-Target zero-banned / single-`h3 v0.0.9` / leak gate (root + `ezdl-desktop`) | **PASS** — `0` matches for `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`, `zstd-sys`, `liblzma-sys`; `0` Phase 5 leaks into `dm-core`/`dm-cli`/`dm-native-host`/`ezdl-desktop` |
| `openspec validate --all --strict` | **`21 passed, 0 failed (21 items)`** |
| `drop-basket.json` capability | Untouched (`7` minimal permissions) |
| `cargo-fuzz` targets (`13` total, incl. `fuzz_metalink_xml`, `fuzz_torrent_bencode`) | Verified compiling in CI `Fuzz Targets Build Check` |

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
- `dm-platform::net`: 8-byte-aligned `Vec<u64>` buffer + `ERROR_NO_DATA` on Windows `GetAdaptersAddresses`; Linux `IFNAMSIZ`/empty reject; `idx != 0` guard; Unix `IFF_UP | IFF_RUNNING`.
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
