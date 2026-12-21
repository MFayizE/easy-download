# 07 — Security Threat Model & Secure-by-Default Engineering

**Status:** Stage 0C Approved (Locked)  
**Project:** `EASY DOWNLOAD` (`ezdl` / `ezdl-daemon` / `ezdl-native-host`)  
**Methodology:** Trust-Boundary Data-Flow Modeling + STRIDE + Sharp-Edges & Insecure-Defaults Analysis + Verified 2026 CVE/RustSec Controls

---

## 1. Trust Boundaries & Security Data-Flow Diagram

A download manager sits at one of the highest-risk intersections on a desktop OS: it ingests **untrusted remote URLs, headers, filenames, and multi-gigabyte byte streams**, handles **privileged browser session cookies**, and writes **executable artifacts to the user's filesystem**.

```mermaid
flowchart LR
    subgraph TB1["Untrusted Internet / Remote Hosts (TB-1)"]
        SRV["Remote HTTP/H2/H3/Redirect Servers"]
        PROXY["User-Configured HTTP/SOCKS5 Proxy"]
    end

    subgraph TB2["Untrusted Browser / Web Content (TB-2)"]
        PAGE["Web Pages & Links"]
        EXT["Browser Extension (WXT MV3/Firefox, P3)"]
    end

    subgraph TB3["Desktop Presentation Sandbox (TB-3)"]
        WV["Tauri v2 WebView (Strict CSP, No FS/HTTP Plugins, P2)"]
        TAURI["Tauri Rust Bridge (Thin IPC Client, P2)"]
    end

    subgraph TB4["Trusted Same-User Core Process (TB-4)"]
        NM["ezdl-native-host (P3)"]
        CLI["ezdl CLI (P1)"]
        IPC["dm-ipc (UDS 0600 / Win Pipe SID DACL + Bearer Token)"]
        DAEMON["ezdl-daemon (dm-core + dm-net + dm-storage + dm-db)"]
    end

    subgraph TB5["Local OS Storage & Execution Boundary (TB-5)"]
        FS["User Filesystem (.edpart -> MOTW -> Non-Clobber Rename)"]
        DB["SQLite WAL (rusqlite 0.44+ / SQLite 3.55.0)"]
        SIDECAR["Optional Sidecars & Hooks (argv-only, Opt-In, P4)"]
        WASM["WASM Plugin Sandbox (Deny-by-Default + Fuel/Mem Caps, P6)"]
    end

    PAGE -->|"Link / Media"| EXT
    EXT -->|"Length-Prefixed JSON (stdin/stdout)"| NM
    WV -->|"Least-Priv Tauri Commands"| TAURI
    NM -->|"Bearer + Local IPC"| IPC
    TAURI -->|"Bearer + Local IPC"| IPC
    CLI -->|"Bearer + Local IPC"| IPC
    IPC --> DAEMON
    DAEMON <-->|"Manual Per-Hop Redirects + Connect-Time IP Check + rustls"| SRV
    DAEMON <-->|"Allowed Local Proxy + Blocked Private Target URLs"| PROXY
    DAEMON -->|"Sanitized Path + MOTW + Non-Clobber Rename"| FS
    DAEMON <-->|"Single-Writer WAL (No Plaintext Auth Secrets)"| DB
    DAEMON -.->|"Strict argv Command (Zero Shell)"| SIDECAR
    DAEMON -.->|"Capability-Scoped WASI"| WASM
```

### Trust Boundary Summary
- **TB-1 -> TB-4 (Network Ingress/Egress):** All remote URLs, DNS answers, HTTP headers (`Location`, `Content-Disposition`, `Content-Range`, `ETag`, `Retry-After`), and payloads are **strictly untrusted**.
- **TB-2 -> TB-4 (Browser Extension / Native Messaging) — refined in Phase 3 into three sub-boundaries:**
  - **TB-A (web page → extension):** web content is hostile. The extension has **no persistent content scripts**, no `externally_connectable`, no `web_accessible_resources`; page data enters only through a user-gesture `scripting.executeScript` collector that returns data by value (never `postMessage`) and is treated as untrusted text everywhere.
  - **TB-B (extension → `ezdl-native-host`, Native Messaging stdio):** the browser enforces `allowed_origins`/`allowed_extensions` before launching the host; the host independently verifies `argv` (Chromium origin / Firefox gecko ID) **before reading stdin**, applies strict framing limits (`2 MiB` in / `512 KiB` out), rejects duplicate JSON keys, and decodes only a closed typed protocol. Private windows are invisible to the extension (`incognito: "not_allowed"`).
  - **TB-C (`ezdl-native-host` → `ezdl-daemon`, OS-ACL'd local IPC + 256-bit bearer token):** the host holds the credentials; the extension never sees `daemon.token`, pipe/socket names, or paths. The host forwards a **restricted** enqueue surface (no `dest_dir`, `proxy`, `allow_private_network`, `max_bps`, `max_conns`, `priority_mode`, `expected_checksum`), a 5-name header allowlist, and never sets `allow_private_network`. The daemon re-validates everything (SSRF, `SafeDestPath`, header backstop). Cookies/`Authorization` require explicit consent and live only in daemon memory.
- **TB-3 -> TB-4 (Tauri WebView -> Rust -> Daemon):** Assume the WebView could be compromised via an XSS bug; therefore the WebView has **zero** direct network egress (`tauri-plugin-http` omitted), **zero** recursive FS write scope (`tauri-plugin-fs` write omitted), and **zero** ability to weaken updater signatures or disable SSRF/MOTW policies.
- **TB-4 -> TB-5 (Daemon -> OS / Sidecars / Plugins):** Daemon enforces canonical path confinement, MOTW tagging, strict `argv` process execution, and capability-restricted WASM sandboxing.

---

## 2. STRIDE & Concrete Attack-Surface Matrix

### 2.1 Network Egress, SSRF, Redirects & TLS (`dm-net`)

| Threat (STRIDE) | Attack Vector | Mandatory Mitigation | Verifiable Test |
| :--- | :--- | :--- | :--- |
| **SSRF / Internal Port Scan** *(Information Disclosure / Elevation)* | Malicious link or `302 Location` points to `http://127.0.0.1:8080/admin`, `http://169.254.169.254/latest/meta-data/`, `[::ffff:127.0.0.1]`, or RFC 1918 LAN services. | **Connect-time IP validation** in `SecureConnector` immediately after `DnsResolver` and prior to `socket2::connect()`, blocking loopback, RFC 1918, link-local/metadata, CGNAT, ULA, unspecified, multicast, and IPv4-mapped IPv6 unless `--allow-private-network` is explicitly passed. | Integration test verifying `SSRF_BLOCKED` on direct URL and on `302` redirect hop to loopback/metadata IPs. |
| **Proxy-Mode SSRF** *(Information Disclosure)* | User configures a local proxy (`127.0.0.1:1080` Tor/Clash/VPN), and an attacker redirects a download to `http://127.0.0.1:6379/` or `http://metadata.google.internal/` / `*.localhost`. | **Proxy-Mode Distinction:** Explicitly allow the configured proxy *endpoint* on `127.0.0.1`/`::1`/LAN, while **still blocking** literal loopback/private/link-local/metadata IP hostnames and `localhost`/`*.localhost` in target URLs and redirect `Location` headers unless `--allow-private-network` is set. | Proxy integration test: local SOCKS5 proxy at `127.0.0.1` succeeds for public targets, rejects `http://127.0.0.1/` and `http://169.254.169.254/` targets. |
| **DNS Rebinding (TOCTOU)** *(Spoofing / SSRF)* | Attacker DNS returns public IP with TTL=0 on check #1, then `127.0.0.1` on connect #2. | Resolve **once** via `DnsResolver`, validate the exact `SocketAddr`, and connect directly to that `SocketAddr` (never re-resolving hostname in the connector). | Mock `DnsResolver` test returning alternating public/private IPs verifies single-resolve connect-time enforcement. |
| **Cross-Origin Auth / Cookie Leakage (`CVE-2026-64684`, `CVE-2026-95623`)** *(Information Disclosure)* | Server issues `307`/`308`/`302` to attacker-controlled origin; auto-redirect client replays `Authorization`, `Cookie`, `X-Api-Key`, or custom headers. | Automatic redirects permanently disabled. Manual per-hop redirect loop (`max 10 hops`, `http`/`https` only) compares `(scheme, host, port)` on every hop and **unconditionally strips** `Authorization`, `Proxy-Authorization`, `Cookie`, `X-Api-Key`, and caller-marked sensitive headers on any origin change; blocks `https -> http` downgrade by default. | Local multi-origin mock-server test asserting zero auth/cookie/custom-secret headers arrive at redirect target origin. |
| **TLS Downgrade & Session Secret Leak (`RUSTSEC-2026-0346`, `RUSTSEC-2026-0349`)** *(Tampering / Disclosure)* | Weak cert validation, MITM stripping PQ groups, or logging TLS session values. | Pin `rustls >= 0.23.49` + `aws-lc-rs` + `rustls-platform-verifier 0.7.1`; ban `ring` in `deny.toml`; never log TLS session structs; zero certificate-verification skip flags in default/UI paths. | Negative TLS tests (self-signed, expired, mismatched CN/SAN rejected); `cargo-audit` + `cargo tree -i ring` CI gates. |

---

### 2.2 Filesystem, Filenames, Templates & Finalization (`dm-core`, `dm-storage`, `dm-platform`)

| Threat (STRIDE) | Attack Vector | Mandatory Mitigation | Verifiable Test |
| :--- | :--- | :--- | :--- |
| **Path Traversal & `Content-Disposition` Spoofing** *(Tampering / Elevation)* | Server returns `Content-Disposition: attachment; filename="../../.ssh/authorized_keys"` or `C:\Windows\System32\evil.dll` or `\\attacker\share\x`. | Extract basename only (strip both `/` and `\` segments), reject empty/`.`/`..`, and assert final joined path remains strictly inside canonical `dest_dir`. | `proptest` + `cargo-fuzz` target on `Content-Disposition` & `sanitize_filename` asserting output never escapes `dest_dir`. |
| **Filename-Template Injection** *(Tampering)* | Smart Router template `{domain}/{date}/{name}.{ext}` receives crafted `{name}` or `{domain}` containing `../` or path separators. | Sanitize **each interpolated variable individually** (forbidding path separators & `..`) *before* template substitution, then verify the rendered relative path contains only `Component::Normal` segments inside `dest_dir`. | Unit + `proptest` tests injecting `../`, `\`, NUL bytes into every template variable. |
| **OS-Specific Filename Traps** *(Denial of Service / Spoofing)* | Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`, including `CON.txt`), trailing `.` or space, NTFS ADS colons (`invoice.pdf:evil`, `::$DATA`), Unicode BiDi spoofing (`U+202E` RLO turning `exe.fdp` into `pdf.exe`), control chars (`0x00..0x1F`, `0x7F`), or `> 255`-byte paths. | `dm_core::sanitize::sanitize_filename` strips all ASCII control chars, all Unicode BiDi override/isolate codepoints (`U+202A..U+202E`, `U+2066..U+2069`, `U+200E`, `U+200F`), all `:` characters (blocking ADS injection), trims trailing dots/spaces, prefixes `_` to reserved Windows device stems (even cross-platform for portable safety!), clamps basename UTF-8 length strictly via **`str::floor_char_boundary`** (stabilized in Rust `1.91.0`, available under MSRV `1.95`—preventing multi-byte CJK/Devanagari/emoji UTF-8 panics!) budgeting `255 - ext_len - 7 (.edpart) - 6 (" (999)")` (max stem `<= 200` bytes) so final + `.edpart` + collision filenames never exceed `255` bytes on ext4/APFS, and uses `\\?\` extended-length paths on Windows when full path approaches `MAX_PATH`. | Exhaustive unit + `proptest` matrix covering all reserved device names, BiDi chars, colons, trailing dots, and 300-byte multi-byte UTF-8 (CJK/Devanagari/emoji) stems asserting zero panics and total bytes `<= 255`. |
| **Symlink Escape & Finalize Clobber Race (TOCTOU)** *(Tampering / Elevation)* | Attacker pre-places a symlink at `<dest_dir>/target.zip -> ~/.bashrc` before finalize rename. | Never follow symlinks when resolving destination paths; when `Overwrite = false` (default), use OS non-clobbering atomic rename (`renameat2(RENAME_NOREPLACE)` Linux, `renamex_np(RENAME_EXCL)` macOS, `MoveFileExW(..., 0)` Windows) inside the `name (1).ext` collision loop + Defender sharing-violation backoff retry. | Integration test placing a symlink at destination path verifies rename does **not** overwrite symlink target and writes `name (1).ext` instead. |

---

### 2.3 OS Mark-of-the-Web (MOTW) & Phase 4 Archive Extraction (`CVE-2026-58052`)

| Threat (STRIDE) | Attack Vector | Mandatory Mitigation | Verifiable Test |
| :--- | :--- | :--- | :--- |
| **MOTW Bypass & `:Zone.Identifier` INI CRLF Injection** *(Elevation of Privilege)* | Downloaded `.exe`/`.msi`/`.dmg`/`.app`/script lacks OS quarantine metadata, OR a crafted `HostUrl`/`ReferrerUrl` injects `\r\nZoneId=0` into Windows `:Zone.Identifier` INI content to neutralize SmartScreen. | Apply OS MOTW to `.edpart` **before** atomic rename:<br>• **Windows:** Write `<file>:Zone.Identifier` (`[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=...\r\nHostUrl=...`). After URL parsing, strip userinfo, query strings, AND **all `\r`, `\n`, NUL, and ASCII control characters** so INI directives (`ZoneId=0`) can never be injected.<br>• **macOS:** Write `com.apple.quarantine` with exact Gatekeeper-recognized semicolon-delimited ASCII format **`0081;<unix_ts_hex>;EASY DOWNLOAD;`** (or `0083;...`, strictly omitting the `0x0040` user-approved bit so Gatekeeper/XProtect fire on first launch), plus optional `com.apple.metadata:kMDItemWhereFroms` binary plist with userinfo/query-stripped URLs.<br>• **Linux:** Best-effort `user.xdg.origin.url` xattr.<br>If MOTW write fails on a volume supporting ADS/xattrs, fail finalization rather than silently dropping quarantine! | OS-specific integration test inspecting `:Zone.Identifier` / `com.apple.quarantine` on finalized files + unit test verifying CRLF-injected URLs cannot inject or alter `ZoneId=3`. |
| **Archive Zip-Slip & Symlink-Slip (Phase 4)** *(Tampering / Elevation)* | Malicious `.zip`/`.7z`/`.rar`/`.tar.zst` contains `../../../evil` or a symlink pointing outside extraction root followed by a file write through it. | Canonicalize every member path inside target extraction dir, reject absolute paths/`..`, and **reject symlinks & hardlinks inside archives by default** (fail-closed). | Phase 4 security test suite with crafted zip-slip & symlink-slip archive fixtures. |
| **Decompression Bomb (Phase 4)** *(Denial of Service)* | 10 KB crafted archive expands to 100 GB or 1,000,000 tiny files. | Enforce hard default extraction bounds: `max_total_bytes` (default `10 × archive_size` or configurable cap, e.g., `20 GiB`), `max_file_count` (`50,000`), `max_compression_ratio` (`100:1`, aborting with actionable prompt to override if legitimate). | Phase 4 zip-bomb fixture test verifying clean bounded abort + partial cleanup. |
| **RAR5 / NTFS ADS MOTW Bypass (`CVE-2026-58052`, Phase 4)** *(Elevation of Privilege)* | Crafted archive embeds NTFS ADS member named `:Zone.Identifier:$DATA`, `foo:Zone.Identifier`, or `::$DATA` to strip/overwrite Windows MOTW on extracted executables. | 1. Reject/strip **any** archive member name or metadata stream containing `:` or NTFS stream specifiers (`:$DATA`, `Zone.Identifier`).<br>2. Unconditionally propagate the parent archive's OS MOTW (`Zone.Identifier` / `com.apple.quarantine` / `user.xdg.origin.url`) onto **every** extracted file before exposing it. | Phase 4 Windows/cross-platform test with synthetic `:Zone.Identifier:$DATA` archive member verifying rejection + MOTW presence on all extracted files. |

---

### 2.4 Local IPC, Tauri Desktop Shell & Browser Handoff

| Threat (STRIDE) | Attack Vector | Mandatory Mitigation | Verifiable Test |
| :--- | :--- | :--- | :--- |
| **Local Multi-User Hijacking / CSRF / Localhost DNS Rebinding** *(Spoofing / Elevation)* | Another local user or malicious browser tab sends requests to `ezdl-daemon`. | Zero localhost TCP binding in local mode. Unix: UDS in `0700` dir with `0600` socket. Windows: Named Pipe with SDDL `D:(A;;GA;;;<USER_SID>)` + `reject_remote_clients(true)` + RAII `LocalFree`. Defense-in-depth 256-bit CSPRNG bearer token in `0600`/user-DACL `daemon.token`, verified in constant time. Reject unexpected `Origin` headers. | Cross-user ACL test, missing/wrong bearer token `401` test, unexpected `Origin` rejection test. |
| **Tauri v2 WebView Escalation (`CVE-2026-42184`, `CVE-2026-95623..95627`)** *(Elevation / XSS-to-RCE)* | XSS or malicious navigation invokes privileged IPC, bypasses CSP nonce via `data:`/`blob:`, expands FS scope via dialog, or triggers updater downgrade. | Pin `tauri >= 2.13.1`, `tauri-plugin-updater >= 2.12.0`; strict CSP forbidding `data:` and `blob:` in `script-src` (`CVE-2026-95626`); omit `tauri-plugin-http` (`CVE-2026-95623`) and frontend `tauri-plugin-fs` write scope (`CVE-2026-95627`); block all external navigations via `on_navigation` (`CVE-2026-42184`); enforce update signature + non-downgrade strictly in Rust (`CVE-2026-95624`/`95625`). | Phase 2 capability audit, CSP lint test, navigation-block test, updater downgrade-rejection test. |
| **Cookie / Token Leakage in Logs, DB & MOTW** *(Information Disclosure)* | Sensitive query tokens (`?X-Amz-Signature=...`, `?token=...`), `Authorization`, or `Cookie` headers leak into logs, crash dumps, SQLite history, or Windows `:Zone.Identifier` (`HostUrl`). | 1. Wrap auth headers/tokens in `Redacted<T>` (`Debug`/`Display` always prints `[REDACTED]`).<br>2. Never persist `Authorization`/`Cookie`/`Proxy-Authorization` in SQLite `downloads` (ephemeral in-memory only; scrubbed on completion/cancel).<br>3. Strip URL userinfo (`user:pass@`), query strings (`?...`), and all `\r`/`\n`/NUL/control chars from `Zone.Identifier` (`HostUrl`/`ReferrerUrl`) and macOS `kMDItemWhereFroms` before writing! | Unit test scanning serialized logs, DB rows, and `Zone.Identifier` output to verify zero token/cookie substrings and zero CRLF-injected INI lines appear. |
| **Command Injection in Sidecars & Post-Download Hooks (Phase 4)** *(Elevation / Tampering)* | Filename like `$(rm -rf ~).mp4` or `; calc.exe` passed to `yt-dlp`, `FFmpeg`, or user post-download hook. | **NEVER** invoke `/bin/sh -c` or `cmd.exe /C` with interpolated strings. Invoke all sidecars and hooks strictly via `std::process::Command::new(exe).args(&argv_vec)` with explicit argument array elements (`--` end-of-options separator before paths). Require explicit user opt-in for hooks and managed sidecar SHA-256 verification. | Integration test with metacharacter filenames (`$(touch pwned)`, `; echo hi`, `& calc`) asserting literal argument handling and zero command execution. |
| **Malicious WASM Plugin Escape (Phase 6)** *(Elevation / DoS)* | Untrusted plugin attempts to read `~/.ssh`, exfiltrate cookies, or spin CPU/RAM infinitely. | `wasmtime` WASI sandbox with **deny-by-default** capabilities (no ambient FS/network), explicit per-plugin capability grants (`allowed_hosts`, read-only paths), Wasmtime fuel metering (CPU cap), and StoreLimiter linear memory cap (e.g., `64 MiB`). | Phase 6 hostile WASM test plugins (OOM bomb, infinite loop, unauthorized FS/net access) verifying deterministic trap & isolation. |
| **Remote Daemon Exposure (Phase 6)** *(Spoofing / DoS)* | Docker/NAS remote mode exposed to LAN/Internet. | Disabled by default (`--listen-remote` opt-in). Requires TLS (`rustls`), Argon2id-hashed long-lived API keys (never ephemeral local token), strict CORS `Origin` allowlist, and per-IP token-bucket rate limiting on auth failures. | Phase 6 remote auth rate-limit & CORS negative tests (see §2.8 `T29`–`T43` for the authoritative Phase 6 table). |

### 2.5 Phase 3 — Browser Integration Threats T1–T14 (Browser Extension, Native Messaging Host, Registrar)

Controls and tests are specified in `openspec/changes/phase-3-browser-integration/design.md` §9 and the six capability specs; each row below becomes a test or CI gate.

| # | Threat (STRIDE) | Control | Verification / Status (M3.5) |
| :-- | :-- | :-- | :-- |
| **T1** | **Malicious page spoofs messages / DOM / UI** to the extension (S, T) | No content scripts, `externally_connectable`, `onMessageExternal`, `web_accessible_resources`; every `onMessage`/`onConnect` handler checks `sender.id` and an extension-page `sender.url`; page data rendered as text only | **Implemented & verified:** Gate R-3/R-6/R-7; Vitest hostile `<script>`/`<img>` inertness test; Playwright E2E |
| **T2** | **Compromised renderer reaches Native Messaging** (E) | Only extension contexts can `connectNative`; hosts bound to our IDs by the browser | **Implemented & verified:** Manifest gate R-1..R-14; release binary rejects dev origin (exit `3`) |
| **T3** | **Rogue extension ID launches the host** (S, E) | `allowed_origins`/`allowed_extensions` + host `argv` verification, exit `3` before any I/O; dev IDs absent from release binaries | **Implemented & verified:** `caller.rs` tests + 6-target `release.yml` byte-absence & exit `3` check |
| **T4** | **Header/cookie exfiltration** across origins, profiles, private windows (I) | Default-deny consent; exact-URL + store-scoped cookie reads (`item.cookieStoreId` first on Firefox); host allowlist; `dm-net` cross-origin stripping; daemon memory-only; `incognito: "not_allowed"` | **Implemented & verified:** `credentials.ts` tests; `m32_browser_flows.rs` cross-origin 302 test (`CVE-2026-64684`); R-12 |
| **T5** | **CR/LF injection, traversal, SSRF** via URL/filename/header (T, E) | Triple validation (extension → host → daemon); host builds the request itself; private networks never allowed from the browser | **Implemented & verified:** `fuzz_native_frame`/`sanitize` compile CI; `m34-e2e.mjs` SSRF rejection (`127.0.0.1:9`) |
| **T6** | **npm supply chain** (typosquat, install scripts, poisoned update) (T) | Exact pins, committed lockfile, `npm ci --ignore-scripts`, audit gate, reproducible zips, strict CSP (no runtime code loading) | **Implemented & verified:** `extension-ci`, `extension-reproducibility`, R-9 |
| **T7** | **DoS** (frame/enqueue floods, slow-loris) (D) | Frame caps, `10 s` partial-frame deadline, `500` items/frame, `20/s` token bucket, `8` in flight, daemon body/WS limits | **Implemented & verified:** `frame_alloc_limit.rs`, `binary_stdio.rs`, `daemon_integration.rs` |
| **T8** | **Forged `confirm`/`abort_handoff`/`refresh` against other jobs** (T, E) | UUID validation; abort restricted to this session's unconfirmed ids; daemon identity verification decides refresh | **Implemented & verified:** `session.rs` tests (`not_abortable`, `409`) + `m35-e2e.mjs` wrong-file `409` |
| **T9** | **Hostile LinkGrabber input** (giant lists, ReDoS, markup) (D, T) | Caps (`5,000` links, `8 KiB` URL), time-sliced regex with hard `1.5 s` cap, text-only rendering | **Implemented & verified:** `m35.test.ts` (20k stress, ReDoS cap, hostile text inertness, sequence refusal) |
| **T10** | **Tampered or foreign registration** (T, S) | Marker description, printed plan, refuse `foreign`, user-writable-only stable dir, side-config owner/mode/canonical-path checks | **Implemented & verified:** `register.rs` tests (shared manifest + foreign preservation), HKCU round-trip |
| **T11** | **Protocol skew** old host/new extension (D) | `hello` negotiation; auto-capture disabled on mismatch | **Implemented & verified:** `binary_stdio.rs` + `nativePort.ts` mismatch latch |
| **T12** | **Store-account compromise ⇒ malicious update** (E) | Minimal/optional permissions, 2FA + two owners (process), host binds IDs not versions, reproducible signed releases | **Process / store submission** (`docs/release/phase-3-store-listings.md`; residual risk accepted) |
| **T13** | **Second download manager acts first / duplicate handling** (T) | Re-check `in_progress`; commit-after-confirm + `abort_handoff`; daemon `dedup_warning` shown | **Implemented** (third-party co-existence manual check deferred to release QA) |
| **T14** | **Stale or swapped host copy** (T) | `hello.host_version` vs app version in `status`; refresh copy within the already-consented path; marker + path checks | **Implemented & verified:** `register.rs` tests + Desktop Browser Integration UI |

### 2.6 Phase 4 — Media Streams, Safe Extraction & Automation Threats T15–T22

| ID | Threat / Abuse Case | Mitigation | Verification Status |
| :--- | :--- | :--- | :--- |
| **T15** | **Zip-slip / symlink-slip / SUID escape** (T, E) | Custom pure-Rust per-entry extractor, canonical dest containment, pre-existing dir-symlink refusal in `move_tree_no_clobber`, fail-closed link rejection, `mode & 0o0777` | **Implemented & verified:** `archive_security.rs` + `m45_security_exit.rs` (`m45_1`) + `fuzz_archive_member_paths` (CI compile) |
| **T16** | **Decompression bomb** CPU/disk/RAM (D) | Streaming actual-byte caps (`10×` / `20 GiB`, `50,000` files, `100:1` ratio) | **Implemented & verified:** `archive_security.rs` (`zip` `17 ms`, `tar.gz` `51 ms`) + `m45_security_exit.rs` (`m45_1`, `< 2 s`) |
| **T17** | **`CVE-2026-58052`** NTFS ADS MOTW bypass (E, T) | Reject any `:` / `:$DATA` / `Zone.Identifier` member; enforce `ZoneId >= 3` & strip macOS `0x0040`; unconditionally propagate parent MOTW | **Implemented & verified:** `archive_security.rs` + `motw.rs` tests + `m45_security_exit.rs` (`m45_1`) |
| **T18** | **Sidecar / AV / Hook / Player command injection & `PATH` hijacking** (E, T) | Discrete `Command::new(exe).args(&argv)` only; `--no-config --no-exec --`; SHA-256 pinned sidecars (`0700`, non-symlink); explicit canonical `PATH` approval; ID-only preview & player launch | **Implemented & verified:** `m42_security.rs` + `m43_postproc.rs` + `m45_security_exit.rs` (`m45_3`, `m45_4`) |
| **T19** | **Poisoned or MITM'd sidecar binary** (T, E) | HTTPS-only managed install (`!allow_private_for_test`), mandatory SHA-256 verification vs official sums & `sidecars.json` before install and before every exec | **Implemented & verified:** `m43_postproc.rs` (`part_a_install_managed_sidecar_rejects_plaintext_http`) + `m45_security_exit.rs` (`m45_2`) |
| **T20** | **Malicious HLS/DASH manifest parser DoS / DRM bypass** (D, T) | Daemon-side `<= 2 MiB` bounded fetch (`connect-src 'none'` intact), linear scanner, `#EXT-X-SESSION-KEY:` + FairPlay/Widevine/PlayReady `DrmUnsupported` refusal | **Implemented & verified:** `m43_postproc.rs` + `fuzz_hls_dash_manifest` (CI compile) + `m45-e2e.mjs` (Chromium live DRM + SSRF refusal) |
| **T21** | **Poisoned sibling checksum file DoS** (D, I) | Same-origin fetch only, `<= 64 KiB` cap, strict parser, auto-computed `SHA-256`/`SHA-512` on BLAKE3-only downloads | **Implemented & verified:** `m43_postproc.rs` + `fuzz_checksum_file` (CI compile) |
| **T22** | **API key / webhook / archive password / clipboard leak** (I) | `keyring-core` native OS stores + Portable RAM-only vault (`memory_only == true`), write-only `/v1/vault/{kind}`, `Redacted<String>`, webhook URL token scrubbing, Rust-only `arboard` parked in tray, IPC allowlists | **Implemented & verified:** `secret_leak.rs` (`m44_args_redact_secrets_and_responses_stay_clean`), `m45_security_exit.rs` (`m45_5`, `m45_6_7_8`), `check-tauri-security.mjs` |

### 2.7 Phase 5 — Multi-Protocol, Cloud/AI Resolvers, DoH & VPN Kill-Switch Threats T23–T28

| ID | Threat / Abuse Case | Mitigation | Verification Status |
| :--- | :--- | :--- | :--- |
| **T23** | **Metalink XXE / Billion Laughs / mirror hash poisoning** (D, T) | `<= 1 MiB` cap, `roxmltree 0.21.3` (no external entities / DTD entity expansion rejected), per-piece (`<= 32 MiB` bounded in-flight RAM) + full-file hash verification, per-mirror SSRF/redirect checks, FAT32 `4 GiB` fail-fast | **Implemented & verified:** `dm-protocols` Metalink tests + `m55_phase5_exit.rs` + `fuzz_metalink_xml` (CI compile) |
| **T24** | **Torrent path traversal / reserved names / ADS / partial-file leak / missing MOTW** (T, E) | Reuse `SafeDestPath` + `sanitize_member_path`; `.torrent` / BEP-9 `<= 16 MiB` + `<= 50k` files + `xt=` hash check; unselected boundary bytes isolated in hidden `.edpart` pad file; **unconditional OS MOTW on every completed selected torrent file** | **Implemented & verified:** `torrent_webseed.rs` + `m55_phase5_exit.rs` + `fuzz_torrent_bencode` (CI compile) |
| **T25** | **Torrent tracker / WebSeed SSRF & LAN peer leak** (I, E) | HTTP/HTTPS trackers, BEP-15 UDP trackers (via `resolve_and_validate` + `is_peer_ip_allowed`), & percent-encoded BEP-19 WebSeeds route through `dm-net` SSRF guard; poisoned-peer eviction; duplicate-block accounting guard; BEP-27 disables DHT/PEX/LSD on private torrents; `dht`/`utp` deferred fail-closed (`RUSTSEC-2026-0293` / `0543`); **zero search/indexers** | **Implemented & verified:** `torrent_webseed.rs` + `m55_phase5_exit.rs` |
| **T26** | **SFTP host-key MITM & FTPS downgrade / CRLF injection** (S, T, E) | Pure-Rust `russh 0.66.2` + `russh-sftp 4.0.0`, app-owned `known_hosts` (multi-key + `\|1\|` hashed read-only `~/.ssh/known_hosts` in Standard; zero host `~/.ssh` in Portable) + explicit TOFU pin (changed key fails hard with `409`); `suppaftp 13.1.0` explicit/implicit TLS default (plaintext `ftp://` refused unless opted in), passive NAT workaround + `passive_stream_builder` routed through `validate_ip` + `enforce_binding_policy` + `dial_tcp_tuned`; `\r\n\0` rejected + `SecretVault` | **Implemented & verified:** `sftp_ftps_cloud.rs` + `m55_phase5_exit.rs` |
| **T27** | **AWS SigV4 / HF token / GitHub PAT leakage** (I) | 3-layer synced 11-kind `SecretVault` allowlist (`Redacted<String>`, RAM-only Portable Mode, write-only `/v1/vault/{kind}` with `GET -> 405`), static non-echoing `validate_vault_kind` errors, `#[serde(deny_unknown_fields)]` on Phase 5 IPC/Tauri args; `allow_private_network = false` on custom S3 endpoints; SigV4 canonical query preserves `+` as `%2B`; auth/`x-amz-security-token` stripped on cross-origin 302 redirects (HF direct same-origin `200` preserves token) | **Implemented & verified:** `sftp_ftps_cloud.rs` + `secret_leak.rs` + `commands.rs` validation tests + `m55_phase5_exit.rs` |
| **T28** | **DoH DNS-rebinding & VPN kill-switch TCP/UDP leak** (S, I, E) | `hickory-resolver 0.26.4` (`BoundTokioRuntimeProvider` binds DoH TCP via `dial_tcp_tuned` + `enforce_binding_policy`); bootstrap IPs checked via `validate_ip(ip, false)`; custom `:port` support; unified `resolve_and_validate` across HTTP/FTPS/SFTP/UDP trackers; cross-platform NIC binding (`SO_BINDTODEVICE` Linux fail-closed on `EPERM`, `IP_BOUND_IF`/`IPV6_BOUND_IF` macOS, `IP_UNICAST_IF` BE vs `IPV6_UNICAST_IF` host order Windows); `vpn_kill_switch` aborts with `VpnKillSwitchTriggered` / `InterfaceDown` and zero packets on default route | **Implemented & verified:** `dm-platform/src/net.rs`, `dm-net/src/dns.rs`, `sftp_ftps_cloud.rs`, `m55_phase5_exit.rs` |

### 2.8 Phase 6 — Remote Daemon, Web UI, TUI, OCI Packaging & WASM Plugin Threats T29–T43

| ID | Threat (STRIDE) | Mitigation | Automated gate |
| :--- | :--- | :--- | :--- |
| **T29** | **Remote listener unintentionally exposed / unauthenticated access** (S, E) | `--listen-remote` opt-in; TLS-only; plaintext non-loopback needs `--insecure-allow-plaintext-remote` (+`insecure:true`, cookie login off); refuse start with zero keys, unsafe key file | `remote_default_off`, `remote_refuses_plaintext_nonloopback`, `remote_requires_a_key` — **Implemented (M6.1):** `startup_refusals_exit_nonzero_and_name_the_offending_flag`, `group_or_world_readable_tls_key_is_refused` (Windows: protected `D:P` owner-only DACL via `dm-platform::file_is_owner_only`), `plaintext_override_reports_insecure_warns_and_disables_cookie_login`, `m61_no_default_sockets` (a default daemon opens `0` TCP listeners) |
| **T30** | **API-key brute force; Argon2 CPU/memory exhaustion; oversized-token DoS** (S, D) | `>256`-byte pre-reject; per-IP bucket + lockout; `Semaphore(4)` + `spawn_blocking` + `503`; verified-key cache; 256-bit keys; uniform `401` | 10k-attempt → `429` test; saturation-vs-cache test; `fuzz_remote_auth_header` — **Implemented (M6.1):** `oversized_malformed_and_url_credentials_never_reach_argon2`, `ten_thousand_guesses_lock_out_the_ip_and_bypass_argon2`, `bounded_argon2_pool_answers_503_retry_after_without_charging_the_bucket`, `fuzz_remote_auth_header`; S6.1 `21.85 ms` median |
| **T31** | **Timing / key-id enumeration oracle** (I) | dummy Argon2 for unknown ids; `subtle` compares; linear constant-time cache scan | statistical timing-uniformity test — **Implemented (M6.1):** `failure_classes_cost_identical_work_and_cache_hits_cost_none` (unknown id, wrong secret and revoked key each cost exactly one Argon2 run; the dummy PHC carries the real `(m,t,p)`). A wall-clock statistical test was replaced by this deterministic work-equivalence counter |
| **T32** | **Session fixation/hijack, CSRF, login CSRF, cross-site WebSocket hijacking** (S, T) | `__Host-` `HttpOnly; Secure; SameSite=Strict` cookie, rotate on login, server-side store, `X-EZDL-CSRF` + exact `Origin` (login included), WS `Origin` + cookie, WS sub-caps, no token in URL | cookie-attribute, missing-CSRF `403`, foreign-Origin login/WS `403` tests; Playwright cross-origin test — **Implemented (M6.1; M6.2 fix):** `cookie_login_sets_hardened_cookie_and_enforces_origin_csrf_and_rotation`, `websocket_requires_credential_checks_origin_and_enforces_remote_sub_caps`, `local_revoke_kills_cached_bearer_and_live_cookie_session_on_the_next_request`. HTTP/2 clients may split the cookie list across several `cookie` fields, so `extract_session_cookie` reads all of them (combined `<= 8192 B`, non-ASCII/control rejected, two different session ids ⇒ no session). Playwright cross-origin: M6.3 |
| **T33** | **Remote privilege escalation via admin-class routes** (hooks argv RCE, sidecar path approval, power, shutdown, vault write, destination paths, `allow_private_network`, network settings, host-key pin) (E, T) | static deny-by-default scope table; `local-only` class never routed; `admin` needs `--remote-admin`; `--remote-dest-root` jail on all path-bearing routes (symlink-safe); private network forced `false` | route-enumeration completeness + every-route × scope matrix; jail/symlink-escape tests — **Implemented (M6.1; M6.2 fix):** `every_declared_route_has_a_policy_row_and_every_row_is_declared`, `scope_route_matrix_matches_the_static_policy_table`, `remote_enqueue_is_ssrf_blocked_and_confined_to_the_destination_jail`. The jail also refuses `:`, NUL and control characters in not-yet-existing path tails (NTFS alternate-data-stream smuggling) |
| **T34** | **Secret readback / leakage** (vault, keys, cookies, logs, errors, health) (I) | `GET /v1/vault/*` unrouted everywhere; `Redacted<T>`; errors never echo input; keys shown once; only Argon2id verifiers stored | vault `405` over HTTPS; sentinel log scan; zero plaintext in DB/WAL/SHM/resume dir — **Implemented (M6.1; M6.2):** `url_secrets_are_rejected_and_never_logged`, `m61_resume` sentinel scan of DB/WAL/SHM/`resume/`; `ezdl --remote` takes the key only from `--token-env` (no `--token` argv exists) and never echoes it (`remote_cli` sentinel tests over stdout, stderr and `--json`) |
| **T35** | **Web UI XSS / supply-chain compromise / remote assets** (T, I, E) | strict CSP header (`img-src 'self'`), no `{@html}`, no remote origins, exact pins + lockfile + `--ignore-scripts`, `check-web-security.mjs` `W-1`…`W-8`, supply-chain audit on the real lockfile | CSP header test; `W-*` negative fixtures; `npm audit --audit-level=high`; reproducible build — **Planned (M6.3):** no web UI ships in M6.1/M6.2 |
| **T36** | **TLS misconfiguration / downgrade / private-key exposure** (T, I) | rustls defaults (TLS 1.2+, no legacy suites), ALPN `h2`/`http/1.1`, key must be owner-only, never logged/`Debug`; `--pin-sha256` verifies handshake signature (P7) | TLS 1.0/1.1 refusal test; key-permission refusal; valid-pin-wrong-signature fails — **Implemented (M6.1; M6.2):** `tls_listener_negotiates_alpn_and_refuses_tls10_tls11_and_plaintext`, `group_or_world_readable_tls_key_is_refused`; **P7:** `PinnedLeafCertVerifier` (`dm-ipc/src/remote_tls.rs`) proven by `valid_pin_with_a_forged_handshake_signature_is_rejected_on_tls13_and_tls12` (live impersonator: genuine pinned certificate, unrelated signing key), `verifier_delegates_signature_checks_and_rejects_a_corrupted_signed_message`, `validity_window_is_enforced_inclusively_even_when_the_pin_matches`, `expired_and_not_yet_valid_pinned_certificates_fail_a_live_handshake`, `wrong_pin_fails_the_tls_handshake_before_any_http_request`; `help_exposes_no_skip_verify_flag_and_no_token_argv` (no skip-verify switch exists; the old `relink --no-verify` is now `--skip-blake3`) |
| **T37** | **Reverse-proxy spoofing** (`X-Forwarded-For` rate-limit bypass, fake `https`) (S) | headers ignored unless `--trust-proxy` **and** peer in `--trusted-proxy-cidrs`; right-to-left walk; non-loopback needs explicit CIDRs | spoofed-header tests (left-most spoof, untrusted peer, no flag) — **Implemented (M6.1):** `forwarded_headers_are_ignored_unless_trust_proxy_and_walked_right_to_left`, `spoofed_forwarded_for_cannot_evade_the_lockout_through_the_real_listener` |
| **T38** | **Container escape / over-privilege / secrets baked into layers / unpinned base** (E, I) | digest-pinned distroless non-root, read-only rootfs, cap-drop ALL, no-new-privileges, secrets as mounted files, no shell | `docker-smoke` on amd64+arm64; `docker history`/`inspect` secret scan; unpinned-base gate |
| **T39** | **Hostile/malicious WASM plugin** (CPU/memory/stack bomb, structural bomb, `start` fn, capability escape, SSRF via fetch, path traversal) (D, E, I, T) | out-of-process host; `EnforcedLimits::strict()`, `allow_start_fn(false)`, fuel, `StoreLimits`, `.wasm <= 8 MiB`; watchdog kill; zero WASI; mediated `fetch`/`read_file`; no secrets passed; signed + approved | hostile-plugin suite; `fuzz_plugin_manifest`, `fuzz_plugin_frame`; environment/handle inspection test |
| **T40** | **Terminal escape-sequence injection via TUI strings** (T, I) | sanitizer drops C0/C1/ESC/bidi, clamps widths (over ratatui's filter); TUI never executes data | OSC/CSI/bidi/long-line fixture test |
| **T41** | **Remote-enqueue SSRF from the NAS into its LAN / metadata endpoints** (E, I) | private network forced `false` for remote callers; dm-net connect-time IP deny-list unchanged | remote enqueue of loopback/`169.254.169.254`/RFC1918 ⇒ `SSRF_BLOCKED` — **Implemented (M6.1; M6.2):** `remote_enqueue_is_ssrf_blocked_and_confined_to_the_destination_jail`; through the CLI: `pinned_self_signed_remote_serves_status_list_add_and_refuses_ssrf` (`ezdl --remote … add http://127.0.0.1:9/x --allow-private-network` ⇒ SSRF refusal) |
| **T42** | **Slowloris / handshake & connection exhaustion; remote WS starvation of local clients** (D) | `10 s` handshake timeout, `256`-connection semaphore, h2 limits, `2 MiB` body cap, remote WS `8`/`4` sub-caps inside `32` | slow-handshake and 300-connection flood tests; WS starvation test — **Implemented (M6.1; M6.2):** `slow_handshakes_and_a_connection_flood_do_not_starve_the_daemon`, `websocket_requires_credential_checks_origin_and_enforces_remote_sub_caps`; `TCP_NODELAY` is set on every accepted remote socket (no Nagle/delayed-ACK stalls on small HTTP/1.1 and WebSocket frames) |
| **T43** | **Plugin update tampering / rollback** (T) | detached Ed25519 signature, SHA-256 user approval, version monotonicity; Web assets compiled into the signed release | tamper/rollback tests |

---

## 3. Hard Resource-Exhaustion DoS Bounds (Secure Defaults)

Every untrusted parser and queue enforces strict compile-time or bounded-default limits:

| Surface | Hard Default Limit | Behavior on Exceeding Limit |
| :--- | :--- | :--- |
| **URL Length** | `8 KiB` (`8,192` bytes) | Reject with `400 INVALID_URL` |
| **HTTP Response Header Block** | `64 KiB` total / `100` headers max | Abort connection (`NetError::HeadersTooLarge`) |
| **Redirect Chain** | `10` hops max (plus cycle detection) | Abort with `NetError::TooManyRedirects` |
| **Per-Download Write Buffer** | `16 MiB` default (`32 MiB` hard ceiling) | Async semaphore backpressure pauses socket reads |
| **Max Connections Per Download** | Adaptive `1..8` default (`16` hard ceiling) | Clamped at `16`; host policy may clamp lower |
| **Max Concurrent Active Downloads** | `4` default (`16` hard ceiling) | Remaining tasks stay `Queued` |
| **IPC HTTP JSON Request Body** | `2 MiB` (`axum::extract::DefaultBodyLimit`) | Reject with `413 Payload Too Large` |
| **Concurrent Local WS Subscribers** | `32` max, `256`-event bounded channel each | Lagged client receives `Lagged` frame & resyncs |
| **FTS5 Search Query Input** | `256` chars / `16` sanitized tokens | Deterministically truncated/quoted; never throws syntax error |
| **Smart Refresh Verification Sample** | `<= 1 MiB` (Block 0) | Hard `Take` byte limit on verification stream |

---

## 4. Sharp-Edges & API Footgun Prevention Checklist

Applying Trail of Bits *Sharp Edges* & *Insecure Defaults* principles to `EASY DOWNLOAD`'s Rust API design:

1. **Make Unsanitized Paths Unrepresentable:** `StorageBackend::prepare` and `finalize` accept a validated newtype `SafeDestPath` constructible **only** via `dm_core::sanitize::resolve_safe_dest(dest_dir, raw_name)`—never raw `PathBuf` or `&str` from HTTP headers.
2. **Make Unvalidated Redirects Unrepresentable:** `dm-net` exposes no public raw `hyper` client bypassing `SecureConnector` + manual redirect loop; there is **one** audited egress function for all HTTP operations.
3. **Make Secret Logging Unrepresentable:** Credentials, cookies, proxy passwords, and bearer tokens live exclusively in `Redacted<String>` (wrapping `zeroize` or zero-on-drop semantics where practical, custom `Debug` emitting `[REDACTED]`).
4. **Make `blake3::hazmat` Misuse Unrepresentable:** `blake3::hazmat` calls are confined strictly inside a single small audited module `dm_storage::merkle` exposing only `hash_aligned_1mib_block(block_index, bytes)` and `fold_chaining_values(total_len, cvs)`—verified exhaustively by `proptest` against `blake3::hash()`.
5. **Make Win32 Heap Leaks Unrepresentable:** All `windows-sys` `LocalAlloc` outputs (`ConvertSidToStringSidW`, `ConvertStringSecurityDescriptorToSecurityDescriptorW`) are immediately wrapped in `LocalAllocGuard` with `Drop -> LocalFree` inside `dm-platform::windows`.
6. **Fail-Closed Defaults:** `--allow-private-network` defaults `false`; `https -> http` redirect downgrade defaults `false`; archive symlink extraction defaults `false`; overwrite-existing-file defaults `false`; remote daemon listener defaults `off`; VirusTotal hash lookup & telemetry default `off` (telemetry does not exist).
