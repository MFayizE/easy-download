# Design: Phase 4 — Media Streams, Safe Auto-Extraction & Post-Download Automation

> **Status:** **Gate 2 LOCKED (`ADR-017`–`ADR-021` `ACCEPTED`)** — Architect rulings `OD-4.1`–`OD-4.6` and all 4 Gate 2 security refinements locked. **No `Cargo.toml` or Phase 4 application code changes yet** (awaiting Gate 2 sign-off before `M4.1`).  
> **Companion Research:** [`docs/architecture/10_PHASE_4_MEDIA_AND_AUTOMATION_RESEARCH.md`](../../../docs/architecture/10_PHASE_4_MEDIA_AND_AUTOMATION_RESEARCH.md)

---

## 1. Acyclic Crate & Workspace Architecture (`ADR-017` — `ACCEPTED`)

Add **one** cohesive crate: **`crates/dm-postproc`** (11th workspace member, `OD-4.5`). Keeping archive extraction, media sidecars, manifest inspection, and post-processing inside `dm-postproc` avoids fragmenting tiny crates while strictly protecting existing thin-client boundaries:

```text
dm-protocol (zero I/O)
   ▲
dm-platform (OS FFI: MOTW, ACLs, local time, process kill)
   ▲
dm-core (pure traits, SafeDestPath, state machine)
   ▲
dm-net (SecureHttpTransport: SSRF-safe webhooks, VT hash-only, sibling checksums, sidecar/manifest fetch)
   ▲
dm-storage (coalesced writer, BLAKE3 Merkle, safe finalizer)
   ▲
dm-postproc (NEW: safe pure-Rust archives, yt-dlp/FFmpeg runner, manifest DRM classifier, AV/VT, hooks, webhooks, keyring vault)
   ▲
dm-daemon (composition root; exposes additive /v1 routes & PostProcessor orchestration)
```

**Unchanged thin-client boundaries (CI-enforced on all 6 Tier-1 targets):**
- `dm-core`: zero I/O, zero archive/media/keyring deps.
- `dm-cli`, `dm-native-host`, `ezdl-desktop`: **ZERO** `dm-postproc`, `zip`, `sevenz-rust2`, `tar`, `flate2`, `bzip2`, `ruzstd`, `lzma-rust2`, `keyring-core`, `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`.
- `ezdl-desktop` adds `arboard 3.7.0` (`default-features = false, features = ["wayland-data-control"]`, `MIT OR Apache-2.0` + Windows `clipboard-win 5.5.0` `BSL-1.0`) **strictly in Rust** for the opt-in Clipboard Monitor — **zero** `tauri-plugin-clipboard-manager` WebView exposure.

---

## 2. Safe Auto-Extraction Pipeline (`ADR-018` — `ACCEPTED`, `CVE-2026-58052` Hardened)

**Locked 100% Pure-Rust Archive Stack (`OD-4.2`):**
- `.zip`: `zip 9.10.0` (`default-features = false, features = ["aes-crypto", "deflate-flate2", "bzip2", "lzma", "xz"]` — omits C `zstd-sys`).
- `.7z` (incl. multi-volume `.7z.001`): `sevenz-rust2 0.28.0` (`Apache-2.0`, patches `RUSTSEC-2026-0624`).
- `.tar`: `tar 0.4.47` (`MIT OR Apache-2.0`, never `tokio-tar`).
- `.tar.gz` / `.tar.bz2` / `.tar.zst` / `.tar.xz`: `flate2 1.1.11` (pure-Rust `miniz_oxide`), `bzip2 0.6.1` (`libbz2-rs-sys`), `ruzstd 0.9.1` (patches `RUSTSEC-2026-0344`), `lzma-rust2 0.26.1` (`default-features = false, features = ["std", "xz", "optimization"]`, `XzReader`). **Zero C `-sys` archive builds across all 6 Tier-1 targets.**

**Golden rule:** **NEVER** call library convenience methods like `ZipArchive::extract()` or `tar::Archive::unpack()`. Implement one audited custom extractor loop over validated entry metadata inside `dm-postproc::archive`:

1. **Staging Root:** Extract into a sibling temp directory (`.ezdl-extract-<uuid>/`) on the same volume, then move/expose atomically only on success. On failure or bomb abort, remove the staging directory cleanly.
2. **Entry Path Sanitizer (Fail-Closed):**
   - Reject absolute paths, drive prefixes (`C:\`), UNC prefixes (`\\`), `..` segments, NUL/control chars, and Windows reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`).
   - **NTFS ADS / `CVE-2026-58052` Guard:** Reject **any** entry name or metadata stream containing `:` (blocks `:Zone.Identifier:$DATA`, `foo:Zone.Identifier`, `::$DATA`). Also strip Windows trailing dots/spaces.
   - Verify canonical parent stays strictly inside the staging root on every write.
3. **Link & Mode Hardening:** Reject **symlinks, hardlinks, FIFOs, sockets, and device nodes** by default (`fail-closed`). Strip SUID/SGID/sticky bits (`mode & 0o0777`) on Unix.
4. **Decompression Bomb Bounds (Configurable, Hard Defaults):**
   - `max_total_bytes`: `min(10 × archive_size, 20 GiB)` (override requires explicit user flag/prompt).
   - `max_file_count`: `50,000`.
   - `max_compression_ratio`: `100:1` measured on **actual bytes written** (never trusting header-declared sizes).
   - `max_nesting_depth`: `1` (nested archives stay ordinary files unless user enables one extra pass).
5. **Unconditional OS MOTW Propagation:** Before exposing **any** extracted file outside the staging dir, copy the parent archive's OS MOTW (`:Zone.Identifier` on Windows, `com.apple.quarantine` on macOS, `user.xdg.origin.url` on Linux) onto every extracted regular file via `dm-platform::motw`.
6. **Smart Single-Folder Unwrap & Verified Cleanup:**
   - If the staging root contains a single top-level directory and zero loose files, unwrap one level to avoid `foo/foo/...`.
   - Delete source archive **only** when configured (`delete_archive_after_extract = false` by default), extraction succeeded 100%, and (if expected checksum exists) archive integrity passed.
7. **Password Vault (`keyring-core 1.1.0` + OS Native Stores; `OD-4.3` Portable Policy):**
   - **Standard Mode:** Store optional user-saved archive passwords, VirusTotal API key, and webhook secrets in Windows Credential Manager (`windows-native-keyring-store 1.1.0`), macOS Keychain (`apple-native-keyring-store 1.0.3`), or Linux Secret Service (`zbus-secret-service-keyring-store 1.0.1` with **`features = ["rt-tokio-crypto-rust"]`** — pure-Rust crypto, banning `crypto-openssl`/`openssl-sys`). Never store plaintext in SQLite or logs (`Redacted<String>` in RAM).
   - **Linux D-Bus Notice Hygiene Note (`M4.2` Gate):** Live audit proved `zbus-secret-service-keyring-store 1.0.1` pins `secret-service 5.2.0` → `zbus 5.19.0`, overlapping Phase 2's 3 approved Linux-only `unmaintained` notices (`RUSTSEC-2026-0370/0371/0372`, review `2027-03-19`). Root `ci.yml` currently runs `cargo audit --deny warnings` with zero ignores, so at `M4.2` either adopt a `zbus 6` update / `secret-service 6.0.0` directly behind `SecretVault` OR explicitly add the 3 Linux-only review-dated ignores matching `desktop-supply-chain`.
   - **Portable Mode (`OD-4.3` — LOCKED):** Fail-closed **in-memory per session only** — never write VT keys, webhook secrets, or archive passwords to host OS credential stores or USB disk.
8. **Multi-Volume `.7z.001` / `.part1.rar` & External `.rar` Sidecar:**
   - Wait until all sibling volume parts finish before extracting.
   - `.rar` routes strictly to a user-installed/explicitly approved `7z` or `unrar` binary via `argv` array (`-y`, `-o<staging>`, `--`), running the **exact same** post-extraction ADS/symlink/MOTW audit over the staging directory before exposing files.

---

## 3. Managed Media Sidecars & Instant Media Preview (`ADR-019` — `ACCEPTED`)

1. **Sidecar Manager & Anti-`PATH`-Hijack Controls (`dm-postproc::sidecars`):**
   - Managed sidecars under `<app_data>/sidecars/` (Standard) or `<portable_root>/data/sidecars/` (Portable) are **SHA-256 pinned in `sidecars.json`**, verified non-symlink (`symlink_metadata`) with user-owned permissions (`0700` Unix) **before every execution**.
   - System `PATH` discovery is **suggestion-only** until the user explicitly approves that exact canonical absolute path in Settings; download directories are **never** auto-scanned for executables.
   - Downloads route via `dm-net` `SecureHttpTransport`: `yt-dlp` verified against official `SHA2-256SUMS`; `FFmpeg` verified against official `.sha256` / `checksums.sha256`.
   - **FFmpeg Build Variant (`OD-4.4` — LOCKED):** **LGPL default** (lossless `-c copy` remux, `-movflags +faststart`, chapters, subtitles, thumbnail embedding) + **optional explicit GPL toggle** behind a clear GPLv3 license disclosure for `libx264`/`libx265` transcoding.
2. **Hardened Subprocess Runner (`argv`-Only) & Verified Upstream Remux Recipes (`OD-4.1`):**
   - `OD-4.1` locked: **skip** installing `n0an/ffmpeg-skill` into `skills-lock.json` and avoid manual vendoring. Standard lossless recipes used directly:
     - Remux MPEG-TS / MKV / WebM stream to MP4: `["-nostdin", "-y", "-i", src, "-c", "copy", "-movflags", "+faststart", "--", dst]`
     - Embed chapters/metadata/subtitles: `["-nostdin", "-y", "-i", video, "-i", subs, "-map", "0", "-map", "1", "-c", "copy", "-c:s", "mov_text", "-movflags", "+faststart", "--", dst]`
     - Embed cover thumbnail: `["-nostdin", "-y", "-i", video, "-i", thumb, "-map", "0", "-map", "1", "-c", "copy", "-disposition:v:1", "attached_pic", "--", dst]`
   - `yt-dlp` mandatory hardening flags: `--no-config`, `--no-exec`, `--no-playlist` (unless user opts into playlist), `--newline`, `--progress`, `--`. Optional SponsorBlock (`--sponsorblock-remove`) strictly **OFF by default**.
   - Bounded line reader (`<= 16 KiB/line`) parsing progress into daemon `DownloadEvent`s; `CancellationToken` terminates the entire process tree (Windows Job Object / Unix process group) in `< 1 s`.
3. **Instant Media Preview (Desktop — ID-Only & Media-Only):**
   - When Phase 1's `HeadTailPreview` emits `MediaPreviewReady`, Desktop Inspector enables **"Preview in player"**.
   - Calls Tauri command `preview_media { id }` (accepts **ONLY** a validated `download_id` — never a player exe or file path from WebView!).
   - Daemon verifies the download is a media file (`video/*`/`audio/*` MIME or safe media extension — **refusing executables/scripts**!) and returns its owned `.edpart` path; Rust launches ONLY the Settings-configured player binary strictly via `argv` (`[player_exe, "--", part_path]`).

---

## 4. Network-Free Browser Stream Sniffer, LinkGrabber v2 & Rust Clipboard Monitor (`ADR-020` — `ACCEPTED`)

1. **Stream Sniffer — Extension Stays 100% Network-Free (`connect-src 'none'`, `R-6` Unchanged!):**
   - Reuses existing optional `webRequest` + `<all_urls>` grant (`onHeadersReceived` + `onBeforeRequest`). **ZERO** new extension permissions and **ZERO** `fetch()` / `XMLHttpRequest` calls from `apps/extension`.
   - Captures **only** stream URL, MIME, `Content-Length`, `tabId`, page title, and `referrer` into bounded `storage.session` LRU (`<= 20`/tab, `<= 100` global, cleared on tab close/nav).
   - **Daemon-Side `inspect_stream` RPC:** Clicking inspect/send invokes closed native-host RPC `inspect_stream { url, referrer?, headers?, consent }` -> `ezdl-daemon` fetches the manifest (`<= 2 MiB` cap) via `dm-net` `SecureHttpTransport` (SSRF-safe, `allow_private_network = false`) and classifies DRM inside `dm-postproc::media::manifest` (fuzzed by `fuzz_hls_dash_manifest`):
     - FairPlay (`SAMPLE-AES` + `com.apple.streamingkeydelivery`), Widevine (`edef8ba9-79d6-4ace-a3c8-27dcd51d21ed` / `com.widevine.alpha`), PlayReady (`9a04f079-9840-4286-ab92-e65be0885f95` / `MSPR`) ⇒ **`DRM — Unsupported`** badge with zero download CTA.
     - Clear / non-DRM streams offer 1-click **"Send to EASY DOWNLOAD"** via `native-host` (`source: "stream_sniffer"` / `POST /v1/media/enqueue`).
2. **Visual LinkGrabber v2:**
   - Adds collapsible **Nested Packages** grouping captured links by domain, file preset/MIME, or custom regex group.
   - Gallery pagination helper (detects `?page=N` / `/page/N` style links inside the current capture for explicit user-driven follow-up; zero background scraping).
3. **Desktop Clipboard Monitor (Rust-Side Only, OFF by Default):**
   - Implemented **strictly inside Rust** (`ezdl-desktop` background watcher using `arboard 3.7.0` `default-features = false, features = ["wayland-data-control"]` — **zero** `tauri-plugin-clipboard-manager` WebView capability so XSS can never silently read clipboard passwords!).
   - Strictly **OFF by default** (explicit toggle in Settings & tray). Debounces (`500 ms`), validates strict `http`/`https`, ignores duplicates and password-manager hints where available, and shows a compact toast to enqueue (never silently starts a download).

---

## 5. Post-Download Automation Pipeline (`ADR-021` — `ACCEPTED`)

Executed sequentially on `Completed` downloads via `PostProcessor` trait (each step independently opt-in; failure never deletes the completed file):

1. **Same-Origin Sibling Checksum Auto-Fetch (Opt-In):** Probes `.sha256`, `.sha512`, or `SHA256SUMS` on the **exact same origin** via `dm-net` (`<= 64 KiB` cap, zero cross-origin auth leakage). Strict bounded parser; records verdict in SQLite history.
2. **Local Antivirus Scan (Opt-In, OFF by default):**
   - Windows: `%ProgramFiles%\Windows Defender\MpCmdRun.exe` `["-Scan", "-ScanType", "3", "-File", path]`; exit `0` = clean, exit `2` = **warning / threat or scan error (manual review required)**.
   - Unix/Optional: `clamscan` / `clamdscan` `["--no-summary", "--", path]`; `0` clean, `1` threat, `2` error.
3. **VirusTotal v3 Hash-Only Lookup (Opt-In, OFF by default):**
   - `GET https://www.virustotal.com/api/v3/files/{sha256}` with `x-apikey` in `Redacted<String>` from OS vault (or session RAM in Portable Mode), routed through `dm-net` `SecureHttpTransport`. Enforces `4 req/min` token bucket; **never uploads files**.
4. **`argv`-Only User Hooks & SSRF-Safe Webhooks (Opt-In):**
   - Hooks configured as `{ exe, args_template: Vec<String> }` substituting `{file}`, `{dir}`, `{filename}`, `{sha256}` as discrete `argv` elements (zero shell parsing; `60 s` timeout).
   - Webhooks (Discord / Telegram / ntfy / generic JSON) keep URLs/tokens in `Redacted<String>` (OS vault / Portable RAM), routed via `dm-net` `SecureHttpTransport` (SSRF-protected by default).
5. **Post-Queue Power Actions (Session-Scoped, Opt-In):** Never persisted across restarts. When queue drains to `0` active/queued, Desktop displays a **`60 s` cancelable countdown** before invoking OS sleep/shutdown.

---

## 6. Threat Model Extension (`T15–T22`) & Fuzz Targets

| # | Threat | Control | Test / Fuzz Target |
| :-- | :-- | :-- | :-- |
| **T15** | Zip-slip / symlink-slip / SUID escape | Custom extractor, canonical containment, fail-closed link rejection, `mode & 0o0777` | `fuzz_archive_member_paths` + crafted fixtures |
| **T16** | Decompression bomb (CPU/disk/RAM) | `10×` / `20 GiB`, `50,000` files, `100:1` ratio on actual written bytes | Zip/zstd/7z/xz bomb integration tests |
| **T17** | **`CVE-2026-58052`** NTFS ADS MOTW bypass | Reject any `:` / `:$DATA` / `Zone.Identifier` member; unconditionally propagate parent MOTW | Windows + cross-OS ADS fixture test |
| **T18** | Sidecar / AV / Hook / Player command injection & `PATH` hijacking | `Command::new(exe).args(&argv)` only; SHA-256 pinned sidecars (`0700`, non-symlink); explicit canonical `PATH` approval; `--no-config --no-exec --` | Metacharacter filenames (`$(id)`, `; echo`, `& calc`) + symlink/tamper tests |
| **T19** | Poisoned sidecar binary | Mandatory SHA-256 verification against official sums & `sidecars.json` before install/run | Tampered-binary negative test |
| **T20** | Malicious HLS/DASH manifest parser DoS | Daemon-side `<= 2 MiB` fetch (`connect-src 'none'` intact), linear scanner, DRM refusal | `fuzz_hls_dash_manifest` |
| **T21** | Poisoned sibling checksum file DoS | Same-origin, `<= 64 KiB` cap, strict parser | `fuzz_checksum_file` |
| **T22** | API key / webhook / archive password / clipboard leak | `keyring-core` native stores + Portable RAM-only + `Redacted<String>` + Rust-only `arboard` | Secret-leak tests & WebView boundary audit |

---

## 7. Additive `/v1` IPC API, Native Host RPC & SQLite Additions

- `GET /v1/sidecars` · `POST /v1/sidecars/{name}/install` (`{ variant: "lgpl"|"gpl", license_accepted: bool }`) · `POST /v1/sidecars/{name}/approve-path` · `DELETE /v1/sidecars/{name}`
- `POST /v1/media/inspect` (SSRF-safe manifest fetch `<= 2 MiB` + DRM verdict) · `POST /v1/media/enqueue`
- `POST /v1/downloads/{id}/extract` (optional in-memory password override, `delete_archive`)
- `POST /v1/downloads/{id}/preview` (ID-only; daemon verifies media MIME/ext and returns owned `.edpart` path for Rust-side player launch **only**)
- `GET/PUT /v1/postproc/settings`
- `POST /v1/vault/{kind}` / `DELETE /v1/vault/{kind}` (write-only; never returns plaintext!)
- Native Messaging Host v1 additive closed RPCs: `inspect_stream { url, referrer?, headers?, consent }` and `enqueue` accepting `source: "stream_sniffer"`.
- Additive SQLite columns/tables: `postproc_status`, `av_verdict`, `vt_summary_json`, `extracted_to` (zero secrets).

---

## 8. Locked Decisions Ledger (`OD-4.1`–`OD-4.6`)

- **`OD-4.1` (`n0an/ffmpeg-skill`):** **SKIPPED** (`skills-lock.json` unmodified); verified upstream FFmpeg remux recipes documented directly in §3.2.
- **`OD-4.2` (Archive Compression):** **LOCKED 100% Pure-Rust Default** (`zip 9.10.0` `default-features = false`, `sevenz-rust2 0.28.0`, `tar 0.4.47`, `flate2 1.1.11`, `bzip2 0.6.1`, `ruzstd 0.9.1`, `lzma-rust2 0.26.1` `default-features = false`). Zero C `-sys` archive builds.
- **`OD-4.3` (Portable Secrets):** **LOCKED Fail-Closed In-Memory Per Session Only** (zero host keychain or USB persistence).
- **`OD-4.4` (`FFmpeg` Build Variant):** **LOCKED LGPL Default** + optional explicit GPLv3-disclosed toggle for `libx264`/`libx265`.
- **`OD-4.5` (Crate Layout):** **LOCKED Single `crates/dm-postproc`** (11th acyclic crate).
- **`OD-4.6` (Playwright CI):** **DONE** in Part A (`extension-e2e-chromium` & `extension-e2e-firefox` required jobs in `ci.yml`).
