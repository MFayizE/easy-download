<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme-banner-dark.svg" />
  <img src="docs/assets/readme-banner-light.svg" alt="Downdeck: multi-protocol download manager, written in Rust" width="100%" />
</picture>

# Downdeck (`downdeck` / `downdeck-daemon`)

A cross-platform, open-source (`MIT OR Apache-2.0`), daemon-first download manager written in Rust — engineered as a modern, high-reliability successor to Internet Download Manager (IDM).

> **Current Status:** ✅ **Phase 1 MVP Complete & Archived** (`phase-1-core-engine-mvp`, [`docs/benchmarks/phase-1-baseline.md`](docs/benchmarks/phase-1-baseline.md)) · ✅ **Phase 2 Desktop App Complete & Archived** (`phase-2-desktop-app`, Tauri v2.13.1 + Svelte 5.61.1; [`docs/benchmarks/phase-2-desktop-baseline.md`](docs/benchmarks/phase-2-desktop-baseline.md)) · ✅ **Phase 3 Browser Integration Complete & Archived** (`phase-3-browser-integration`, [`docs/benchmarks/phase-3-browser-baseline.md`](docs/benchmarks/phase-3-browser-baseline.md)) · ✅ **Phase 4 Media, Safe Auto-Extraction & Automation Complete & Archived** (`phase-4-media-and-automation`, [`docs/benchmarks/phase-4-media-baseline.md`](docs/benchmarks/phase-4-media-baseline.md)) · ✅ **Phase 5 Multi-Protocol, Cloud/AI Resolvers, DoH & VPN Kill-Switch Complete & Archived** (`phase-5-multi-protocol`, Milestones 5.1–5.5: `dm-protocols` Metalink/BitTorrent+WebSeed/SFTP/FTPS/S3/HF/GH, `hickory-resolver` DoH, cross-platform NIC binding & kill-switch, 11-kind write-only `SecretVault`; `21/21` CI GREEN, all 6 Tier-1 native installers `8.00–14.52 MB` — [`docs/benchmarks/phase-5-multi-protocol-baseline.md`](docs/benchmarks/phase-5-multi-protocol-baseline.md)) · ✅ **Phase 6 Remote Daemon, Web UI, TUI, Container Image & WASM Plugins Complete & Archived** (`phase-6-remote-and-plugins`, [`docs/benchmarks/phase-6-remote-baseline.md`](docs/benchmarks/phase-6-remote-baseline.md)) · ✅ **Phase 7 Native Media Engine & v1.1 Pack Complete & Archived** (`phase-7-native-media-and-ux`, [`docs/benchmarks/phase-7-native-media-baseline.md`](docs/benchmarks/phase-7-native-media-baseline.md)) · ✅ **Phase 8 Downdeck Rebrand & UI Overhaul Complete & Archived** (`phase-8-downdeck-rebrand-and-ui`, [`docs/benchmarks/phase-8-downdeck-baseline.md`](docs/benchmarks/phase-8-downdeck-baseline.md)). Phase 0 architecture (`docs/architecture/01..09`, ADRs 001–026) remains locked.

---

## Key Differentiators

- **Adaptive Segmentation (AIMD + Throughput-Delta):** Starts conservatively and scales workers only while aggregate throughput improves (`>= +10%`), backing off cleanly on `429`/`503`/`403` rate limits instead of slamming servers with fixed connection counts. Supports `1 MiB`-aligned dynamic in-half splitting, tail-chunk hedging, and `HeadTailPreview` (`moov`-atom) priority scheduling.
- **Modern Secure Networking (`dm-net`):** HTTP/1.1 & HTTP/2 (`hyper` + `rustls` + `aws-lc-rs` + `rustls-platform-verifier`, zero `ring`, zero `reqwest`), isolated auto-fallback HTTP/3 (`quinn` + `h3`, `250 ms` Happy Eyeballs + circuit breaker), HTTP `CONNECT` & SOCKS5h proxies (`fast-socks5`), connect-time + proxy-mode SSRF defense, and manual per-hop redirect sanitization (`CVE-2026-64684`).
- **Reduced-Copy Coalesced Disk I/O & Instant `O(1)` Completion:** Bounded `16 MiB` per-download write-back buffer, single-owner positioned disk writers, filesystem capability probing (NTFS unprivileged `FSCTL_SET_SPARSE`, APFS `F_PREALLOCATE`, ext4 `fallocate`, exFAT lazy growth, FAT32 `4 GiB` fail-fast), `< 1 ms` zero-reread BLAKE3 verification via `blake3::hazmat` Merkle folding, CRLF-safe OS Mark-of-the-Web (MOTW), and TOCTOU-safe non-clobbering atomic rename.
- **Crash-Safe SQLite WAL Ledger & Portable Mode:** Bundled SQLite `3.55.0` (`rusqlite >= 0.44`, patching `RUSTSEC-2026-0459`), single-writer actor (`BEGIN IMMEDIATE`), sanitized FTS5 permanent history (*Relocated/Missing* tracking — never auto-purged), proven `W1–W6` crash recovery, and true portable mode (`./data/`).
- **OS-Secured Local IPC & Multi-Client Architecture:** Unix Domain Sockets (`0700`/`0600`) and custom Windows Named Pipes (current-user SID DACL + `reject_remote_clients` + concurrent pipe rotation) layered with constant-time 256-bit bearer auth, serving `downdeck` CLI (Phase 1), Tauri v2 Desktop UI (Phase 2), WXT Browser Extensions (Phase 3), and Remote Web UI (Phase 6).

---

## Remote, Terminal, Container & Plugins (Phase 6)

Everything that listens on a network or runs third-party code is off by default.

- **Remote daemon:** build `downdeck-daemon` with `--features remote,web-ui`, then opt in with `--listen-remote` (TLS, scoped API keys). The default daemon opens no TCP socket.
- **Clients:** `downdeck --remote https://…` (key from `DOWNDECK_REMOTE_TOKEN`, optional `--pin-sha256`), `downdeck tui`, and the same-origin Web UI.
- **Container and systemd:** [`docker/`](docker/), [`packaging/systemd/`](packaging/systemd/), [`docs/deployment/docker-and-systemd.md`](docs/deployment/docker-and-systemd.md).
- **WASM plugins:** source builds only (`--features plugins` plus the `downdeck-plugin-host` binary); the release installers and the container image do not include them. See [`examples/plugins/`](examples/plugins/).

---

## Streams, Hand-Off, MCP & Package Managers (Phase 7)

- **HLS and DASH without extra programs:** `downdeck stream inspect <url>` and `downdeck stream add <url>` save a finished, unprotected stream as `.mp4`. Live and DRM-protected streams are refused. Other sites still need the optional `yt-dlp` sidecar.
- **`curl` import:** paste a copied `curl` command into the desktop app or give it to `downdeck add`. The command is read as text and never run.
- **Why is it slow?** Each download can explain what limits it, from the numbers the daemon already has.
- **Metered connections:** an optional setting pauses downloads on a metered connection and resumes only those.
- **Hand-off:** `downdeck handoff` moves a download to another Downdeck daemon.
- **`downdeck mcp`:** a local MCP server over standard input and output, read-only unless started with `--allow-write`.
- **After the download:** checksum files, minisign signatures, antivirus scan, extraction, hooks, webhooks and signed receipts, each only when you ask for it.
- **Package managers:** each release build makes Winget, Scoop, Homebrew and AUR files ([`packaging/manifests/`](packaging/manifests/README.md)). Nothing is submitted automatically.

---

## One Interface Everywhere (Phase 8)

- **Desktop:** one dialog for links, `curl` commands, torrent, Metalink and stream downloads; a searchable settings window; an inspector that explains why a download is slow. `F1` lists every shortcut.
- **Web UI and extension:** the same colours, icons and wording. The Web UI fits a phone.
- **Terminal:** `downdeck tui` has the same status colours and respects `NO_COLOR`.
- **Works offline:** the font (Manrope, OFL-1.1) and the icons (Feather, MIT) are part of the program. Their licences ship with it.

- **First start:** one screen shows which browsers are connected and offers the free helpers (`yt-dlp` with Deno, `FFmpeg`). The Windows installer asks the same with two ticks. Downdeck loads only what you tick, and checks it; no installer contains a helper.
- **Archives:** extract one now or when it is complete, with a password, from the save window, the list or the details. Each archive gets a folder of its own.
- **More for power users:** named queues with their own limits and hours, a watch folder for lists of links, MP3, MP4 and cutting with `FFmpeg`, several addresses for one file, and the links of all pages of a list in the browser.

---

## Locked SLO Targets

| Metric | Target SLO |
| :--- | :--- |
| Headless `downdeck-daemon` idle RAM | `< 25 MB` RSS |
| Desktop minimized-to-tray idle RAM (Phase 2) | `< 40 MB` combined RSS (`window.destroy()`) |
| Desktop active window RAM (50k rows + 4 active) | `< 180 MB` combined RSS |
| Desktop installer size (excl. optional sidecars) | `< 20 MB` |
| Peak throughput (loopback / LAN) | `>= 1 Gbps` (`>= 125 MB/s`), `<= 16 MiB` write buffer |
| `10 GiB` 100% completion latency | `< 50 ms` (`O(1)` rename + `< 1 ms` BLAKE3 fold) |
| Crash recovery integrity | `0` silent byte corruption (`<= 8–16 MiB` rollback window) |
| Permanent history FTS5 search (`50,000+` rows) | `< 50 ms` p95 |

---

## Acyclic 13-Crate Rust Workspace (`edition = "2024"`, MSRV `1.95`)

| Crate | Role |
| :--- | :--- |
| `crates/dm-protocol` | Zero-I/O versioned `/v1/...` wire DTOs, events, error envelopes, `Redacted<T>` |
| `crates/dm-platform` | Isolated OS FFI boundary (paths, lockfiles, FS probe, sparse/pre-alloc, MOTW, non-clobber rename, IPC ACLs, NIC binding, process groups, power actions) |
| `crates/dm-core` | Pure I/O-free domain core (traits, `SafeDestPath`, `SmartRouter`, state machine, AIMD scheduler, Smart Refresh) |
| `crates/dm-net` | Secure HTTP/1.1, HTTP/2, isolated auto-fallback HTTP/3, HTTP/SOCKS5h proxies, optional `hickory-resolver` DoH, NIC binding, SSRF & manual redirects |
| `crates/dm-storage` | Bounded `16 MiB` coalescing positioned disk writer, `blake3::hazmat` Merkle folder, safe finalizer |
| `crates/dm-db` | SQLite WAL single-writer actor, read pool, sanitized FTS5 permanent history, `W1–W6` crash recovery |
| `crates/dm-postproc` | Pure-Rust safe archive extractor (`CVE-2026-58052` + MOTW), `SecretVault`, opt-in media/RAR sidecars, AV/VT/hooks/webhooks |
| `crates/dm-protocols` | Metalink (`.meta4`/`.metalink`), modular BitTorrent + BEP-19 WebSeed, pure-Rust SFTP (`russh` + TOFU), FTPS (`suppaftp`), zero-SDK S3 SigV4 / HF Hub / GitHub Releases & LFS |
| `crates/dm-ipc` | Feature-gated (`server` / `client`) `axum` UDS/Named Pipe server and `hyper` + `tokio-tungstenite` client |
| `crates/dm-daemon` | Composition root binary (`downdeck-daemon`) |
| `crates/dm-cli` | Thin CLI binary (`downdeck`) with zero SQLite or server dependencies |
| `crates/dm-native-host` | Native Messaging host (`downdeck-native-host`) & explicit opt-in per-user browser registrar (zero TLS/SQLite/GUI deps) |
| `crates/dm-plugins` | Sandboxed WASM plugins (`wasmi`): the out-of-process `downdeck-plugin-host` and, behind `supervisor`, the daemon-side registry and supervisor |

---

## Build & Verify

```bash
# Format & strict Clippy (pedantic + unwrap_used = deny + unsafe_code = deny outside dm-platform)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Run unit, integration & property-based tests
cargo test --workspace

# Supply-chain & banned-crate checks (per Tier-1 target)
cargo tree --target x86_64-pc-windows-msvc -i ring  # MUST return 0 matches
cargo tree -i reqwest                               # MUST return 0 matches
cargo deny check

# Desktop frontend & Tauri shell (isolated workspace in apps/desktop)
cd apps/desktop
npm ci --ignore-scripts
npm run check && npm run lint && npm test && npm run build && npm run size && npm run security:tauri
```

> **Windows Tier-1 Build Notes:** Non-FIPS `x86_64` builds use MSVC + NASM (or `aws-lc-rs` `prebuilt-nasm`). Windows `aarch64` builds require Visual Studio's C++ Clang Compiler (`clang-cl`) alongside MSVC Build Tools.

---

## Documentation & Specs

- **Foundational Architecture & ADRs:** [`docs/architecture/`](docs/architecture/) (`01_PRODUCT_SCOPE_AND_SLOS.md` through `09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md`)
- **Executable OpenSpec Specs & Archive:** [`openspec/specs/`](openspec/specs/) and [`openspec/changes/archive/`](openspec/changes/archive/)
- **Security Policy & Reporting:** [`SECURITY.md`](SECURITY.md)

---

## License

Dual-licensed under either of:

- **MIT License** ([`LICENSE-MIT`](LICENSE-MIT))
- **Apache License, Version 2.0** ([`LICENSE-APACHE`](LICENSE-APACHE))

at your option. Optional future external sidecars (`yt-dlp`, `FFmpeg`, `UnRAR`) are strictly isolated across process boundaries and never linked into or distributed with the core binaries.
