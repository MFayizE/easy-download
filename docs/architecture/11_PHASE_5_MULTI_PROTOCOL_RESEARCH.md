# Phase 5 Research Matrix — Multi-Protocol, Cloud/AI Drivers, DoH & VPN Kill-Switch

- **Status:** Gate 1 Draft Research (NO `Cargo.toml` edits or Phase 5 code yet)
- **Verification Date:** 2026-12-20 (live `crates.io` JSON API, upstream GitHub/docs, and RustSec queries)
- **Workspace Constraints:** `edition = "2024"`, MSRV `1.95`, `MIT OR Apache-2.0`, zero `ring`, zero `reqwest`, zero `openssl` / `openssl-sys` / `native-tls` on all 6 Tier-1 targets; core desktop installers strictly `< 20 MB` (current Linux `.deb`/`.rpm` = `11.84 MB` / `11.85 MB` → **`~8.15 MB` headroom**).
- **Explicit Non-Goal #4:** **ZERO** built-in torrent search engines, indexers, or piracy scrapers.

---

## 1. Executive Summary of Live Findings

1. **CRITICAL — Top-Level `librqbit 9.1.0` Fails Zero-`reqwest`/Zero-`ring` Gate, Modular Sub-Crates Pass:**
   - Top-level `librqbit 9.1.0` **unconditionally** depends on `reqwest:^0.13` (`opt=False`), `axum-extra:^0.12` (`opt=False`), and `librqbit-tracker-comms:^9.1.0` (which **also** unconditionally pulls `reqwest:^0.13`). Furthermore, its `default-tls` pulls `reqwest/default-tls` (`native-tls`/OpenSSL on Linux) and `rust-tls` pulls `reqwest/rustls` (`ring`).
   - Upstream `ikatson/rqbit` does **not** natively implement **BEP-19 WebSeeds** (`url-list` / `ws=` magnet parameter; tracked conceptually upstream as feature request `#617`).
   - **Recommended Path (Modular `librqbit-*`):** Compose our BitTorrent driver directly on the **`reqwest`-free, `ring`-free, `axum`-free** sub-crates (`librqbit-bencode`, `librqbit-buffers`, `librqbit-core`, `librqbit-peer-protocol`, `librqbit-dht`, `librqbit-utp`, `librqbit-dualstack-sockets`), replacing only `librqbit-tracker-comms` with `dm-net` (HTTP/HTTPS trackers + native **BEP-19 WebSeed**) and a tiny UDP BEP-15 client. Notably, **`librqbit-sha1-wrapper 9.1.0`'s feature named `sha1-ring` actually enables `aws-lc-rs:^1.12` (NOT `ring`!)** — avoiding `crypto-hash`/OpenSSL completely!
2. **Metalink XML (RFC 5854 `.meta4` & v3 `.metalink`):** Prefer **`roxmltree 0.21.3`** (`MIT OR Apache-2.0`, MSRV `1.60`, zero advisories, inherent XXE immunity + built-in Billion Laughs depth/count caps). `quick-xml 0.42.0` (`MIT`, patches `RUSTSEC-2026-0194/0195` `>= 0.41.0`) is also clean if streaming is ever needed.
3. **SFTP & FTPS:** Pure-Rust **`russh 0.66.2`** (`default-features = false`, `aws-lc-rs` backend, patches `RUSTSEC-2026-0494` `>= 0.61.0`, matches our `digest 0.11`/`sha2 0.11`/`getrandom 0.4`/`rand 0.10`!) + **`russh-sftp 4.0.0`** avoids `ssh2`/`libssh2-sys` C/OpenSSL ARM64 build risk. **`suppaftp 13.1.0`** (`default-features = false, features = ["tokio-rustls-aws-lc-rs"]`, patches `RUSTSEC-2026-0271` `>= 10.0.2`) provides clean FTPS with zero `ring`/OpenSSL.
4. **Zero-SDK S3 / R2 / GCS, Hugging Face Hub & GitHub Releases / Git LFS:** **`hmac 0.13.0` is ALREADY in `Cargo.lock`** (matching `digest 0.11.3` + `sha2 0.11.3`). Implementing AWS SigV4 signing, HF Hub `resolve/{rev}/{path}` (`X-Xet-Hash` / 302 LFS fallback + SHA-256), and GitHub Releases (`digest: "sha256:..."`) + Git LFS Batch API directly over `dm-net` adds **`< 100 KB`** code, zero new crypto crates, and inherits 100% of our adaptive segmentation, `16 MiB` coalesced I/O, `blake3::hazmat`, SSRF, proxy, DoH, and NIC-binding stack.
5. **DNS-over-HTTPS (`hickory-resolver 0.26.4`):** Cleanly plugs into Phase 1's `dm_core::traits::DnsResolver` using `default-features = false, features = ["tokio", "system-config", "https-aws-lc-rs", "rustls-platform-verifier"]` (patches `RUSTSEC-2026-0514` `>= 0.26.2`, zero `ring`/OpenSSL). **CRITICAL TRAP AVOIDED:** Do **NOT** enable `h3-aws-lc-rs` on `hickory-resolver` because `hickory-net 0.26.4` pins `h3: ^0.0.8` / `h3-quinn: ^0.0.10`, which would duplicate our `h3 0.0.9` / `h3-quinn 0.0.12`!
6. **Cross-Platform NIC Binding & Fail-Closed VPN Kill-Switch (`dm-platform`):** Exact OS contracts confirmed (including MSDN requirement that Windows `IP_UNICAST_IF` takes **network byte order / big-endian** on `setsockopt` and returns host byte order on `getsockopt`).

---

## 2. Verified Live Crate Matrix (2026-12-20)

| Crate | Latest Stable | MSRV (`<= 1.95`) | License | Official Repo | Advisories / Patched Floor | Zero-`ring`/`reqwest`/`openssl`/`native-tls` (6 Targets) | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `librqbit` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **FAIL** — unconditional `reqwest:^0.13`, `axum-extra:^0.12`, `librqbit-tracker-comms` | **REJECT** (top-level crate) |
| `librqbit-bencode` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **PASS** — pure serde bencode (`anyhow`, `arrayvec`, `atoi`, `bytes`, `thiserror 2`) | **ADOPT** |
| `librqbit-buffers` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **PASS** — `bytes`, `serde` | **ADOPT** |
| `librqbit-core` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **PASS** with `default-features = false, features = ["sha1-ring"]` (`sha1-ring` → `aws-lc-rs`!) | **ADOPT** (verify lockfile in M5.1) |
| `librqbit-sha1-wrapper` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **PASS** with `default-features = false, features = ["sha1-ring"]` → `aws-lc-rs:^1.12` | **ADOPT** |
| `librqbit-peer-protocol` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **PASS** — pure peer wire state/framing | **ADOPT** |
| `librqbit-dht` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | **`RUSTSEC-2026-0543`** (unmaintained `chrono 0.4.46`) | Deferred in M5.2 to preserve zero-ignore `cargo audit --deny warnings` | **DEFERRED** (fail-closed OFF) |
| `librqbit-utp` | `0.7.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | **`RUSTSEC-2026-0293`** (`ringbuf 0.4.8` double-free / CWE-415) | Deferred in M5.2 until upstream upgrades `ringbuf >= 0.5.2` | **DEFERRED** (fail-closed OFF) |
| `librqbit-dualstack-sockets` | `0.7.0` | Edition 2024 | `Apache-2.0` | `ikatson/librqbit-dualstack-sockets` | None found | Pruned in M5.3 Part A (only needed by deferred `dht`/`utp`) | **DEFERRED** |
| `librqbit-tracker-comms` | `9.1.0` | Edition 2024 | `Apache-2.0` | `ikatson/rqbit` | None found | **FAIL** — unconditional `reqwest:^0.13` | **REJECT** (replace via `dm-net` + BEP-15 UDP) |
| `roxmltree` | `0.21.3` | `1.60` | `MIT OR Apache-2.0` | `RazrFalcon/roxmltree` | None found | **PASS** — zero network/C deps, inherent XXE + Billion Laughs caps | **ADOPT** (Metalink XML) |
| `quick-xml` | `0.42.0` | `1.86` | `MIT` | `tafia/quick-xml` | `RUSTSEC-2026-0194/0195` patched `>= 0.41.0` | **PASS** — `default = []`, zero network/C deps | **BACKUP** (streaming option) |
| `russh` | `0.66.2` | `1.89` | `Apache-2.0` | `warp-tech/russh` | `RUSTSEC-2026-0494` patched `>= 0.61.0`; `RUSTSEC-2024-0450` old | **PASS** with `default-features = false` + `aws-lc-rs` (reuses `digest 0.11`, `sha2 0.11`, `rand 0.10`, `getrandom 0.4`) | **ADOPT** (SFTP) |
| `russh-sftp` | `4.0.0` | Edition 2024 | `Apache-2.0` | `AspectUnk/russh-sftp` | None found | **PASS** — `tokio`, `tokio-util` only | **ADOPT** (SFTP) |
| `ssh2` (`libssh2-sys`) | `0.9.6` | — | `MIT/Apache-2.0` | `alexcrichton/ssh2-rs` | C `libssh2` CVEs | **FAIL / HIGH RISK** — C bindings + OpenSSL/Windows ARM64 friction | **REJECT** |
| `suppaftp` | `13.1.0` | `1.88.0` | `MIT OR Apache-2.0` | `veeso/suppaftp` | `RUSTSEC-2026-0271` (CRLF injection) patched `>= 10.0.2` | **PASS** with `default-features = false, features = ["tokio-rustls-aws-lc-rs"]` | **ADOPT** (FTPS + CRLF guard) |
| `hickory-resolver` | `0.26.4` | `1.88` | `MIT OR Apache-2.0` | `hickory-dns/hickory-dns` | `RUSTSEC-2026-0513/0514` (`0514` patched `>= 0.26.2`); recursor-only `0515/0516/0521` | **PASS** with `default-features = false, features = ["tokio", "system-config", "https-aws-lc-rs", "rustls-platform-verifier"]` (NO `h3-aws-lc-rs`!) | **ADOPT** (DoH in `dm-net`) |
| `hmac` | `0.13.0` | `1.85` | `MIT OR Apache-2.0` | `RustCrypto/MACs` | None found | **PASS** — **ALREADY in `Cargo.lock`** (`digest 0.11.3`) | **ADOPT** (AWS SigV4) |

> **Important `librqbit-sha1-wrapper` Verification Note:** In `librqbit-sha1-wrapper 9.1.0`, the feature flag is literally named `sha1-ring`, yet its live `crates.io` dependency definition maps `sha1-ring = ["aws-lc-rs"]` (NOT `ring`). In M5.1 we MUST run `cargo tree --target <tier1> -i ring` across all 6 Tier-1 targets and `cargo deny check` immediately upon adding `librqbit-*` to prove zero `ring` and zero `crypto-hash`/OpenSSL leakage.

> **Important `russh 0.66.2` Feature Hygiene (Verified Live on `crates.io`):** Disable default features and enable `["flate2", "aws-lc-rs", "cipher-aes-ctr", "cipher-aes-gcm", "kex-ecdh", "kex-mlkem", "key-ecdsa", "key-encryption", "key-rsa"]`, omitting legacy `cipher-3des`, `des`, `dsa`, and `ring`. Verbatim `crates.io` feature inspection confirms:
> - **`ssh-ed25519`** is **unconditionally enabled** (`ed25519-dalek:^3 opt=False`, `curve25519-dalek:^5 opt=False`, `ssh-key:^0.7 opt=False feat=[ed25519]`).
> - **`chacha20-poly1305@openssh.com`** has no toggle flag and is built unconditionally alongside `cipher-aes-gcm = []` (backed by `aws-lc-rs`).
> - **`key-encryption`** is included so passphrase-protected OpenSSH private keys (`ssh_passphrase`) decrypt cleanly.
> - **Full `russh 0.66.2` feature table (verbatim):** `_bench`, `aws-lc-rs`, `cipher-3des`, `cipher-aes-cbc`, `cipher-aes-ctr`, `cipher-aes-gcm`, `des`, `dsa`, `hash-sha1`, `kex-dh`, `kex-ecdh`, `kex-mlkem`, `kex-mlkem-nistp`, `kex-sntrup`, `key-dsa`, `key-ecdsa`, `key-encryption`, `key-mldsa`, `key-rsa`, `ring`, `rsa`, `serde`, `sntrup`.

---

## 3. Protocol Architecture & Upstream Proof Notes

### 3.1 BitTorrent + Native BEP-19 WebSeed (Over `dm-net`)
- **Upstream `ikatson/rqbit` Gap:** `url-list` in `.torrent` metadata and `ws=` / `xs=` in magnet URIs are **not** natively supported by upstream `librqbit 9.1.0`.
- **Our Hybrid Architecture:**
  - Parse `.torrent` / bencode via `librqbit-bencode` + `librqbit-core` (bounded `<= 16 MiB` `.torrent` size, safe path normalization reusing `dm-core` / `dm-postproc` rules).
  - Trackers: HTTP/HTTPS announces route strictly through **`dm-net` `SecureHttpTransport`** (inherits SSRF, redirect stripping, proxy, DoH, and NIC binding / kill-switch); UDP trackers (BEP-15) use a small async client bound to the configured NIC socket.
  - **BEP-19 WebSeed:** Treat each `url-list` / `ws=` HTTP(S) URL as a synthetic range-request peer pulling piece-aligned `Range: bytes=start-end` slices through `dm-net` `SecureHttpTransport`, verified against the torrent's SHA-1 (v1) / SHA-256 (v2) piece hashes before marking the piece complete and writing via our positioned storage layer.
  - **Mandatory Security:** Every torrent file path passes `SafeDestPath` + reserved-name + ADS (`:`) + symlink refusal, and **OS MOTW is applied unconditionally to every downloaded torrent file** on completion.

### 3.2 Metalink (RFC 5854 `.meta4` & v3 `.metalink`)
- Fetch/read bounded to `<= 1 MiB` (`Content-Length` + streaming byte cap).
- Parse strictly with **`roxmltree 0.21.3`** (no external DTD/entity resolution, Billion Laughs capped).
- Feed extracted mirror URLs into Phase 1's multi-segment scheduler as a mirror pool (`MultiMirrorDriver`), verifying piece hashes (`SHA-256` / `SHA-1` / `SHA-512` / `MD5`) and full-file digest before `O(1)` atomic finalization. Every mirror URL independently undergoes SSRF, proxy, and redirect checks.

### 3.3 SFTP (`russh` + `russh-sftp`) & FTPS (`suppaftp`)
- **SFTP Host-Key Verification & App-Owned `known_hosts`:**
  - **Standard Mode:** Read `~/.ssh/known_hosts` strictly **read-only**, and write user-approved TOFU pins atomically (`0600` on Unix) ONLY to `<app_data>/config/known_hosts`.
  - **Portable Mode:** Use **ONLY** `<portable_root>/data/config/known_hosts` (**zero** host `~/.ssh` access!).
  - Unknown hosts fail closed returning the SHA-256 host-key fingerprint for explicit **user-approved TOFU pinning**; changed host keys **always fail hard** with a MITM warning (`AcceptAllHostKeys` is **forbidden**!).
- **FTPS TLS-Default:** `ftps://` (implicit TLS 990) and `ftp://` upgraded via explicit `AUTH TLS` (`PBSZ 0` + `PROT P`) are required by default; plaintext unencrypted `FTP` is **refused** unless the user explicitly enables per-download opt-in.
- **CRLF Defense-in-Depth:** Although `suppaftp 13.1.0` patches `RUSTSEC-2026-0271`, our wrapper also rejects `\r`, `\n`, and `\0` in usernames, passwords, and remote paths before issuing any FTP command.
- **Credentials:** Passwords, SSH private keys / passphrases live exclusively in `SecretVault` (`Redacted<String>`, RAM-only in Portable Mode). Zero secrets in URLs, SQLite, logs, or MOTW.

### 3.4 Zero-SDK S3 / R2 / GCS, Hugging Face Hub & GitHub Releases / Git LFS
- **S3 / R2 / GCS:** Implement AWS Signature Version 4 (`AWS4-HMAC-SHA256`) canonical signing using existing **`hmac 0.13.0` + `sha2 0.11.3`** (zero new crates!) producing signed `Authorization` + `x-amz-date` + `x-amz-content-sha256` headers (for R2, GCS S3-interop, MinIO, AWS S3) and streaming directly through `dm-net` `SecureHttpTransport` with full range segmentation! Support presigned URLs directly via standard HTTP driver.
- **Hugging Face Hub (`hf://org/repo/path@rev`):**
  1. Resolve via `https://huggingface.co/{org}/{repo}/resolve/{rev}/{path}` with redirect-following disabled (`Authorization: Bearer <vault_token>` strictly on `huggingface.co` — never leaked on 302 to CDN!).
  2. Read `X-Xet-Hash` / `X-Linked-Etag` (SHA-256 LFS `oid`) / `X-Linked-Size`.
  3. Follow the 302 CDN target cleanly (unauthenticated signed URL) via `dm-net` adaptive segmentation for `50 GB+` LLM weights, verifying SHA-256 when published. *(Full Xet CAS xorb reconstruction can be evaluated as an explicit `OD-5.3` follow-up vs LFS-compatible CDN route.)*
- **GitHub Releases & Git LFS:**
  - GitHub Releases REST API (`GET /repos/{owner}/{repo}/releases/...`) captures immutable asset **`digest: "sha256:<hex>"`** automatically for end-to-end verification.
  - Git LFS Batch API (`POST {repo}.git/info/lfs/objects/batch` with `operation: "download"`, `transfers: ["basic"]`) resolves content-addressed `oid` (SHA-256) + `size` into signed `href` + scoped headers handed to `dm-net`.

### 3.5 DNS-over-HTTPS (`hickory-resolver`) & Cross-Platform NIC Binding / Kill-Switch
- **DoH (`dm-net`):** Optional `DnsResolver` implementation using `hickory-resolver 0.26.4` (`https-aws-lc-rs`, `rustls-platform-verifier`, `tokio`, `system-config`; NO `h3-aws-lc-rs`). Preserves **connect-time SSRF validation** identically to system DNS: resolved `SocketAddr`s are checked against private/loopback/link-local/CGNAT deny-ranges *before* opening TCP/QUIC sockets. Bootstrap DoH endpoints use hardcoded IP literals (e.g., Cloudflare `1.1.1.1` / Quad9 `9.9.9.9` / user-specified HTTPS URL with validated IP) to avoid circular DNS lookups.
- **OS NIC Binding (`dm-platform`):**
  - **Linux:** `setsockopt(SOL_SOCKET, SO_BINDTODEVICE, ifname)` — handles `EPERM` cleanly when unprivileged without `CAP_NET_RAW`, with optional fallback error guidance (never silently falling back to default route when kill-switch is ON!).
  - **macOS:** `setsockopt(IPPROTO_IP, IP_BOUND_IF, ifindex)` and `setsockopt(IPPROTO_IPV6, IPV6_BOUND_IF, ifindex)` (host byte order `u32`).
  - **Windows:** Per MSDN WinSock2 specifications:
    - **`IP_UNICAST_IF` (IPv4):** `setsockopt` requires **network byte order (big-endian)** (`ifindex.to_be()`), whereas `getsockopt` returns host byte order.
    - **`IPV6_UNICAST_IF` (IPv6):** `setsockopt` AND `getsockopt` both use **host byte order** (`ifindex`).
    - Verified by Windows unit tests in `M5.4`, plus optional local adapter IP `bind()`.
- **Fail-Closed VPN Interface Kill-Switch:** Every socket created when `bind_interface` is set MUST bind to that interface *before* `connect()` / `send_to()`. A lightweight link-monitor task watches interface existence/up state (`1 s` poll or OS notification); if the bound interface vanishes or loses IP/up state, all bound transfers immediately pause/abort with `ErrorCode::InterfaceDown` and **NEVER** retry on the default route.

---

## 4. Expected Installer Size Impact (`< 20 MB` Gate)

| Component | Estimated Compressed Release Delta | Basis |
| :--- | ---: | :--- |
| `librqbit-*` sub-crates + UDP BEP-15 + WebSeed | `+1.5 – 2.5 MB` | Modular crates without `reqwest`/`axum-extra` |
| `russh 0.66.2` + `russh-sftp 4.0.0` (minimal features) | `+0.9 – 1.4 MB` | Reuses `aws-lc-rs`, `digest 0.11`, `sha2 0.11`, `rand 0.10` |
| `suppaftp 13.1.0` (`tokio-rustls-aws-lc-rs`) | `+0.25 – 0.4 MB` | Reuses `rustls 0.23` + `tokio-rustls 0.26` |
| `roxmltree 0.21.3` (Metalink v3/v4) | `+0.06 – 0.1 MB` | Tiny no-std-friendly XML parser |
| SigV4 + HF Hub + GitHub Releases / LFS | `+0.05 – 0.1 MB` | Reuses `hmac 0.13` + `sha2 0.11` + `dm-net` |
| `hickory-resolver 0.26.4` (`https-aws-lc-rs`) | `+0.5 – 0.9 MB` | Reuses `h2 0.4`, `rustls`, `rustls-platform-verifier` |
| **Total Estimated Phase 5 Delta** | **`+3.26 – 5.40 MB`** | — |
| **Projected Linux `.deb`/`.rpm` (from `11.84 MB`)** | **`~15.1 – 17.2 MB`** | **PASS (`< 20 MB`, `~2.8–4.9 MB` margin!)** |
| **Projected Windows NSIS (from `7.17 MB`)** | **`~10.4 – 12.6 MB`** | **PASS (`< 20 MB`)** |
| **Projected macOS DMG (from `9.05 MB`)** | **`~12.3 – 14.5 MB`** | **PASS (`< 20 MB`)** |

> If live M5.5 `release.yml` pushes Linux `.deb`/`.rpm` near `19 MB`, `dm-protocols` can gate optional heavy protocols (e.g. `torrent` or `ssh`) via Cargo features or opt-in profile tuning before v1.0.
