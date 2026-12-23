# Phase 7 Research Matrix — Native Media Engine & v1.1 Category-Killer Pack

- **Status:** Gate 1 approved; updated at Gate 2 with the rulings on `OD-7.1`–`OD-7.6` (§10). No `Cargo.toml`, CI or application code was changed.
- **Verification date:** 2026-12-22 (live crates.io API, docs.rs and crate sources, upstream repositories, RustSec `advisory-db` commit `e333f655`, OS vendor documentation and SDK headers).
- **Workspace constraints:** `edition = "2024"`, MSRV `1.95`, `MIT OR Apache-2.0`; zero `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls` on all 6 Tier-1 targets; desktop installers `< 20 MB`; OCI images `<= 60,000,000 B` uncompressed.
- **Evidence tags:** `[SRC]` read in source or official documentation · `[EMP]` measured in throwaway builds outside the repository · `[REPO]` read in this repository · `[EST]` our estimate · `[UNV]` not verified, assigned to a spike in §11.

---

## 1. Executive Summary of Live Findings

1. **`shiguredo_mp4 2026.5.0` can do the job, but it needs a guard and a wrapper.** We remuxed Apple's public fMP4 and MPEG-TS reference streams to faststart `.mp4`, and Chrome decoded both correctly `[EMP]`. Three behaviours would have surprised `M7.1`:
   - **A 112-byte segment made the demuxer allocate 1,491 MiB** (12 million samples, 1.08 s). A pre-check on `trun` sample counts must run before the crate sees any segment.
   - The segment demuxer accepts exactly one `moof` + `mdat` pair. It rejects a leading `styp`, multiple pairs and trailing boxes, all of which real streams contain.
   - The built-in `moov` size estimate was too small on a real stream, so the output silently lost faststart. A two-pass layout fixes it.
2. **There is no stable `shiguredo_m3u8`.** Only `2026.1.0-canary.0` is published, and its repository has since had breaking changes. We recommend extending our own bounded, already fuzzed manifest parser instead.
3. **A ~250-line TS demuxer is not enough.** Apple's reference stream does not align PES packets to video frames, so the simple approach fails on the first segment. Reassembling frames from the elementary stream recovered 1,080 of 1,080 frames. Our estimate for a hardened version is 450–600 lines.
4. **The `arm64` image has a real size lever, but not `opt-level = "z"`.** `opt-level = "z"` on `shiguredo_mp4` saves 336 bytes. Changing the base image from `cc-debian13` to `base-nossl-debian13` plus two copied libraries saves **11,803,047 B** and raises headroom from 1.27 MB to 13.07 MB.
5. **`rmcp` would use 96.5 % of today's `arm64` headroom** (+1,222,208 B, 10 crates new to our lockfile). It pulls in no banned crate. A thin server costs +21,936 B and no crates.
6. **MCP changed its handshake.** Revision `2026-07-28` removed `initialize`. A server written only against the older flow will not work with clients that speak only the new revision, so `downdeck mcp` should support both.
7. **Deno needs installer work.** It ships only as a `.zip` of about 40–44 MB, and its Windows checksum file is PowerShell text that our checksum parser cannot read.
8. **Without an explicit path, `yt-dlp` on Windows looks for `deno.exe` in the current directory before `PATH`.** We must always pass an absolute, verified path.
9. **`windows-sys` has no `INetworkCostManager`.** A small hand-written COM interface works: a live call returned in 2.8 ms.
10. **Path-scoped cookies give no security benefit.** The cookie draft says so directly, and `__Secure-` cookies are weaker than `__Host-` cookies.

### 1.1 Corrections to the Gate 1 brief

| Brief | Finding |
| :--- | :--- |
| `shiguredo_m3u8` `2026.1.0` | Only `2026.1.0-canary.0` exists; no stable release |
| Mux through `Mp4FileMuxer` (or `Fmp4FileMuxer`) | `Fmp4FileMuxer` does not exist; `Mp4FileMuxer` and `Fmp4SegmentMuxer` do |
| ~250-LOC TS/PES/Annex-B/ADTS demuxer | 450–600 LOC once frame reassembly, timestamp wrap and bounds are included `[EST]` |
| `opt-level = "z"` on `shiguredo_mp4` | Saves 336 B |
| `parse_curl_command` in `dm-core` | CI forbids `dm-core` in `dm-cli`, so the CLI could not use it; `dm-protocol` is reachable by the CLI, daemon and desktop `[REPO]` |
| ~350-LOC MCP server | 400–500 LOC to support both protocol generations `[EST]` |
| `INetworkCostManager` via `windows-sys` | Interface not present; only `CoCreateInstance` and `CoInitializeEx` are |
| Tamper-evident JSON receipt | Plain JSON is not tamper-evident; it needs a signature, and a local key proves only which installation wrote it |

---

## 2. Verified Live Crate Matrix (2026-12-22)

| Crate | Latest stable | MSRV | License | Deps | `unsafe` / C code | Advisories | Banned crates (6 targets) | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `shiguredo_mp4` | `2026.5.0` (2026-08-28) | `1.93` | `Apache-2.0` | 0 | 0 / none, no `build.rs` | None | None | **ADOPT**, exact pin, behind a guard (§3) |
| `shiguredo_m3u8` | **none**; `2026.1.0-canary.0` | `1.88` | `Apache-2.0` | 0 | 0 / none | None | None | **REJECT for now** (canary only) |
| `m3u8-rs` | `6.0.1` | not stated | `MIT` | `chrono` mandatory | — | None | None | **REJECT** (`chrono`) |
| `mpeg2ts-reader` | `0.18.2` (2025-01-29) | not stated | `MIT/Apache-2.0` | 4 | 0; some reachable-looking `panic!` calls | None | None | **REJECT** (panics, no frame reassembly) |
| `mpeg2ts` | `0.6.1` (2026-08-11) | — | `MIT` | 0 | 0 | None | None | **REJECT** (one unknown PID or stream type aborts the stream) |
| `dash-mpd` | `0.21.0` | — | — | `reqwest`, `chrono` mandatory | — | — | **FAIL** (`reqwest`) | **REJECT** |
| `re_mp4` / `mp4` | `0.6.0` / `0.14.0` | — | — | — | — | None | — | Not needed; `mp4` is stale (2023) |
| `rmcp` | `3.16.0` (2026-12-17) | `1.88` | `Apache-2.0` | 10 new to our lock | 4 `unsafe` blocks | 4 in 2026, all fixed in `3.16.0` | None | **REJECT** (size, §7) |
| `minisign-verify` | `0.3.2` (2026-12-10) | `1.80` | `MIT` | 0 | 0 | None | None | Not needed (§8) |
| `block2` | `0.6.2` (2025-10-04) | `1.71` | `MIT` | `objc2 0.6.5` → `objc2-encode 4.1.0` | Objective-C block ABI / no C code | None | None | **ADOPT**, macOS daemon only (`OD-7.3`) |
| `aws-lc-rs` | `1.20.0` (locked) | — | — | — | already in tree | None open | None | **REUSE** (AES-128-CBC, Ed25519) |
| `blake2` | `0.11.0` (locked) | — | — | — | already in default daemon tree | — | None | **REUSE** (minisign prehash) |
| `roxmltree` | `0.21.3` (locked) | — | — | — | already in tree | None | None | **REUSE** (DASH MPD) |
| `zbus` | `6.8.0` (locked) | — | — | — | already in daemon tree | None | None | **REUSE**, daemon only (§6) |
| `zip` | `9.10.0` (locked) | — | — | — | already in tree | — | None | **REUSE** (Deno archive) |

"—" means the value was not needed for the verdict and was not recorded.

**Net effect on the default Linux daemon:** 370 → **371** crates. `shiguredo_mp4` is the only addition. CI compares this list exactly; `OD-7.1` approves the change. The macOS daemon also gains `block2`, `objc2` and `objc2-encode`.

**Maintenance risk of `shiguredo_mp4`:** it is actively developed (repository pushed 2026-12-22, fuzz targets present), but the maintainers state that pull requests and issues not first discussed on their Japanese-language Discord get no response `[SRC]`. We should assume we cannot get a fix merged. Zero dependencies and an Apache-2.0 license make a vendored patch practical.

---

## 3. `shiguredo_mp4 2026.5.0` — API Findings

### 3.1 Available APIs `[SRC]`

| Need | API | Notes |
| :--- | :--- | :--- |
| fMP4 demux | `demux::Fmp4SegmentDemuxer`: `new`, `handle_init_segment`, `tracks`, `handle_media_segment -> Vec<Sample>` | Init accepted once; requires `moov` + `mvex` + `trex` |
| Progressive MP4 demux | `demux::Mp4FileDemuxer`, `Fmp4FileDemuxer`, `Mp4FileKindDetector` | |
| MP4 mux | `mux::Mp4FileMuxer`: `initial_boxes_bytes`, `append_sample`, `advance_position`, `finalize` | No I/O of its own; we write the bytes |
| Fragment mux | `mux::Fmp4SegmentMuxer` | Not needed |
| TS video | `bitstream::h264::{parse_annexb_nal_units, annexb_to_length_prefixed, build_avc1_box_from_annexb}`, `h265` equivalents | |
| TS audio | `bitstream::aac::{parse_adts_frame, build_mp4a_box}` | Rejects channel configuration 0 and multi-block frames |

Recognised sample entries: AVC, HEVC, VP8, VP9, AV1, Opus, AAC, FLAC and text tracks. Encrypted entries (`encv`, `enca`) and AC-3/E-AC-3 arrive as `Unknown`. The engine refuses `Unknown`.

Muxer limits: one track per kind (one video, one audio, one subtitle); contiguous sample offsets; constant timescale; no edit list, so start offsets must be folded into sample durations; a video track needs at least one keyframe.

### 3.2 Behaviours that need handling `[EMP]`

| Input | Result | Required handling |
| :--- | :--- | :--- |
| `styp` + `moof` + `mdat` | `expected moof box but got styp` | Our own top-level box splitter |
| Two `moof`/`mdat` pairs, or trailing `free` | `trailing data after mdat` | Splitter feeds one pair at a time and skips `styp`, `sidx`, `prft`, `emsg`, `free` |
| 80 bytes, one `trun`, 8 M samples declared | 826 MiB peak | **Pre-check declared sample counts before calling the crate** |
| 112 bytes, three `trun`s, 12 M samples | **1,491 MiB peak, 1.08 s** | Same guard, summed per segment and per job |
| `estimate_maximum_moov_box_size` on a real stream | Estimate 33,328 B, actual 41,631 B; faststart lost | Two-pass layout |

**Two-pass layout.** Pass 1 runs the muxer over metadata only and reads the exact `moov_box_size()`. Pass 2 reserves that size and writes the file. Both test streams then reported faststart. Pass 1 reads no media data.

### 3.3 End-to-end check `[EMP]`

| Source (Apple public samples) | Output | Decoded in Chrome |
| :--- | :--- | :--- |
| fMP4, separate video and audio playlists, `EXT-X-MAP` + `EXT-X-BYTERANGE` | 960×540, 18.017 s, faststart | Correct frames at 0.5 s, 7.3 s and 16.9 s |
| MPEG-TS, H.264 | 960×540, 18.000 s, faststart | Same mean brightness at all three points |

Not yet covered: AAC inside TS, HEVC in TS, packed `.aac` segments, DASH, streams longer than 18 s (`S7.1`–`S7.4`).

---

## 4. HLS, DASH and MPEG-TS

### 4.1 `shiguredo_m3u8` tag support

The canary supports every tag in the brief `[SRC]`: `EXT-X-MEDIA:TYPE=AUDIO`, `EXT-X-MAP` with byte range, `EXT-X-BYTERANGE`, `EXT-X-KEY` with `METHOD`, `IV`, `URI` and `KEYFORMAT`, `EXT-X-SESSION-KEY` and `EXT-X-DISCONTINUITY`. We still recommend against it:

- a pre-release would be parsing hostile input in the default daemon, with 197 downloads in 90 days and 2 repository stars;
- the repository already contains breaking changes past the published canary;
- its strict RFC validation may reject imperfect playlists that players accept `[EST]`;
- we already own a bounded (`<= 2 MiB`, `<= 128` variants), fuzzed parser with the DRM classifier `[REPO]`. It lacks segment and audio-group extraction.

### 4.2 MPEG-TS

In Apple's reference stream, 1,086 PES packets carry 1,080 frames, and PES payloads begin in the middle of a NAL unit `[EMP]`. The approach that worked was to concatenate the elementary stream, split it at access unit delimiters, and give each PES timestamp to the first frame that starts inside that PES.

A hardened version also needs a fallback for streams without delimiters, ADTS audio, HEVC, 33-bit timestamp wrap, discontinuities, PAT/PMT tolerance for unknown stream types, and size limits. Audio-only renditions may be raw `.aac` segments with an ID3 timestamp instead of TS; Apple's own sample uses them.

### 4.3 Clear-key AES-128

`aws-lc-rs 1.20.0` provides AES-128-CBC with PKCS#7 padding (`cipher::PaddedBlockDecryptingKey::cbc_pkcs7`) `[SRC]`. No new crypto crate is needed. CBC provides no integrity, so a wrong key appears as a padding or demux error and must be reported as such.

**DRM boundary (unchanged):** only `METHOD=NONE` and `METHOD=AES-128` with the `identity` key format are accepted. `SAMPLE-AES`, any other key format, DASH `ContentProtection`, and encrypted sample entries are refused with a clear message. No decryption-module or key-extraction code is written.

---

## 5. `yt-dlp` and the JavaScript Runtime

### 5.1 `yt-dlp 2026.12.12` `[SRC]`

- `--js-runtimes RUNTIME[:PATH]` accepts `deno`, `node`, `quickjs` and `bun`. Only Deno is enabled by default. Minimum versions: Deno 2.3.0, Node 22; Bun is deprecated.
- **Search-order risk:** with no path on Windows, `yt-dlp` checks its own directory, then the **current directory**, then `PATH`. A planted `deno.exe` in a download folder could run. We always pass:

  ```text
  --no-js-runtimes --js-runtimes deno:<verified absolute path> --no-remote-components
  ```

- The challenge-solver scripts are bundled in the official executables, so remote components stay off.
- `yt-dlp` starts Deno with no permissions and with prompts, remote modules, npm and configuration files disabled.
- `SHA2-256SUMS` uses the standard format our parser reads. GitHub also reports a SHA-256 digest for each asset, which gives a second source to compare. A GPG signature exists; verifying it would need an OpenPGP crate.
- `yt-dlp` published several security advisories in 2026 (one example, `GHSA-6v4j-43gg-vj32`, was fixed in `2026.7.4`). A minimum version is needed as well as an update button.

### 5.2 Runtime comparison

| | Deno `v2.9.9` | QuickJS-NG `v0.18.0` | User's own Node ≥ 22 |
| :--- | :--- | :--- | :--- |
| Download | 39.7–44.4 MB `.zip` | 1.2–2.6 MB binary | none |
| Unpacked (Linux arm64) | 87,971,176 B `[EMP]` | same as download | — |
| All 6 targets | Yes | **No Windows arm64 build** | Depends on user |
| Published checksums | Yes | No (GitHub digest only) | Not applicable |
| Sandbox | Denies permissions by default | None; `yt-dlp` passes scripts through temporary files | `yt-dlp` starts it with `--permission` (`--experimental-permission` before 23.5) `[SRC]` |
| License | MIT | MIT | MIT |

**Installer work needed for Deno:** extract exactly one expected member from the `.zip` (the locked `zip` crate is enough), and parse the Windows checksum file, which is PowerShell `Get-FileHash` output (`Hash : <UPPERCASE HEX>`, CRLF). Linux and macOS use the standard format.

Neither runtime is bundled, so installer size is unaffected.

---

## 6. Metered-Network Detection

| OS | API | Access from our tree | Cost |
| :--- | :--- | :--- | :--- |
| Windows 8+ | `INetworkCostManager::GetCost` on `CLSID_NetworkListManager` | Interface missing from `windows-sys 0.101`; hand-written vtable (6 entries) plus the `Win32_System_Com` feature | 0 crates, small `unsafe` block |
| Linux | `org.freedesktop.NetworkManager` property `Metered` (`u`) | `zbus 6.8.0`, already in the daemon tree | 0 crates |
| macOS 10.14+ / 10.15+ | `nw_path_is_expensive` / `nw_path_is_constrained` through `nw_path_monitor_*` | Callback is an Objective-C block, built with `block2 0.6.2` | 3 crates, macOS only: `block2`, `objc2`, `objc2-encode` |

- **Windows `[EMP]`:** a live call returned cost `0x1` (unrestricted) in 2.8 ms. Costs are bit flags: fixed `0x2`, variable `0x4`, over limit `0x10000`, roaming `0x40000`, approaching limit `0x80000`. The WinRT route would need the much heavier `windows` crate and is unnecessary.
- **Linux `[SRC]`:** values are 0 unknown, 1 yes, 2 no, 3 guessed yes, 4 guessed no. NetworkManager's documentation advises treating 3 like 1. Systems without NetworkManager report nothing.
- **macOS `[SRC]`:** read from SDK headers. Not executed (`S7.6`).
- **`block2` check (`OD-7.3`) `[SRC]`:** its only mandatory dependency is `objc2 >=0.6.2, <0.8.0`, which needs only `objc2-encode`. All three are MIT with MSRV `1.71` and have no RustSec advisory. The desktop lockfile already contains the same versions. `objc2-exception-helper`, which compiles C code, is optional and must stay off in the daemon. A hand-built block would avoid the crates, but then the block memory layout would have to be maintained in our own `unsafe` code.
- **Unknown must mean "not metered".** Otherwise every server and container without NetworkManager would stop downloading.
- **Boundary finding `[REPO]`:** `dm-platform` is a dependency of `downdeck`, the native host and the desktop app. `zbus` is currently in none of the first two. The probe must be a `dm-platform` feature enabled only by `dm-daemon`, with a CI check.

---

## 7. MCP: `rmcp` vs a Thin Server

| | `rmcp 3.16.0` (`server`, `transport-io`, no defaults) | Thin server |
| :--- | :--- | :--- |
| Size, Linux arm64 `[EMP]` | **+1,222,208 B** | **+21,936 B** |
| New crates | 10, including `schemars` (mandatory with `server`) | 0 |
| `reqwest` / `ring` / `openssl` | None on 6 targets | None |
| `unsafe` | 4 blocks | 0 |
| 2026 advisories | 4 (`0189`, `0457`, `0461`, `0462`), all fixed | Not applicable |
| Protocol upkeep | Upstream | Ours |

The thin probe implements message framing and tool listing only, so the finished server will be larger; we budget 100 KB `[EST]`.

**Protocol facts `[SRC]`:**

- Revision `2026-07-28` is stateless. There is no `initialize`; each request carries its protocol version and client capabilities in `_meta`; the server must implement `server/discover`; an unsupported version returns error `-32022`.
- Revisions up to `2025-11-25` start with `initialize`. Supporting both covers old and new clients.
- On stdio, each message is one line, stdout carries only MCP messages, and the server exits when stdin closes.
- Tool annotations such as `readOnlyHint` are hints that clients must not trust. Access control has to be enforced in our process.

---

## 8. Remote Web UI, Provenance and Packaging

### 8.1 Cookie naming under `--base-path`

`draft-ietf-httpbis-rfc6265bis-22` is approved and in the RFC Editor queue; it is not yet an RFC. It requires `__Host-` cookies to be `Secure`, have `Path=/` and have no `Domain`. `__Secure-` requires only `Secure`. It also states that the `Path` attribute "cannot be relied upon for security".

| | Keep `__Host-downdeck_session; Path=/` | `__Secure-downdeck_session; Path=/downdeck` |
| :--- | :--- | :--- |
| Another subdomain can overwrite the cookie | **No** | **Yes** |
| Sent to other apps on the same host | Yes | No, on ordinary requests |
| Protects against a malicious app on the same host | No | **No** (same origin: it can call our path directly) |
| Two Downdeck instances on one host | Names collide | Separate |

The only real gain from path scoping is less accidental exposure to neighbouring apps' logs. `__Host-` closes an actual attack. An instance suffix (`__Host-downdeck_session_<id>`) resolves the collision. The documentation should recommend a dedicated hostname, because no cookie setting separates apps that share an origin.

### 8.2 Base path

- The policy table matches on the route template `[REPO]`. Nesting the router would change those templates, so the prefix must be removed **before** routing.
- The Web UI uses absolute `/v1/...` URLs. Relative URLs work with proxies that strip the prefix and with proxies that do not, need no HTML rewriting, and keep the single same-origin fetch site required by `W-9`.

### 8.3 Installable PWA

- A service worker is **not** required for installation. A manifest with a name, 192 px and 512 px icons, `start_url`, `display`, and HTTPS is enough `[SRC, MDN]`.
- Our CSP has `default-src 'none'` and no `manifest-src`, so browsers would block the manifest. One directive, `manifest-src 'self'`, must be added in both the Rust constant and the `W-8` check.
- We recommend no service worker. It would add a second network entry point, and cached pages could outlive a session. Offline use has little value for a remote control page.
- Chrome refuses to register a service worker over an untrusted certificate, according to several developer reports. Whether manifest-only installation works with a self-signed certificate is `[UNV]` (`S7.8`).
- The login form currently sets `autocomplete="off"` `[REPO]`, which works against password managers.

### 8.4 Signatures and receipts

- **minisign** signs a BLAKE2b-512 prehash with Ed25519. `blake2 0.11.0` is already in the default daemon tree through `russh`, and `aws-lc-rs` provides Ed25519. An in-house verifier of about 150 lines `[EST]` adds **no crate** and no second Ed25519 implementation. `minisign-verify` is the fallback.
- A signature is only as good as the key. Fetching the key from the same site as the file proves nothing, so the user must supply or approve it.
- **Receipts** need an Ed25519 signature made with a per-installation key. This detects later edits. It does not prove to a third party where the file came from.

### 8.5 Package-manager manifests

| Channel | Requirement | Status for our unsigned builds |
| :--- | :--- | :--- |
| Winget | Version, locale and installer YAML; silent install; one pull request per version | Unsigned-installer policy not found `[UNV]` |
| Scoop | JSON with URL and SHA-256 per architecture | Our own bucket is the simple route `[UNV]` |
| Homebrew | Cask with version, SHA-256 and URL | **Official cask not eligible:** apps must pass Gatekeeper checks. Our own tap is the only route, and users still meet Gatekeeper |
| AUR | `PKGBUILD` with `sha256sums` | Binary package possible |

`M7.5` generates and validates files only. It publishes nothing.

---

## 9. `arm64` OCI Budget

### 9.1 Today

| | Bytes |
| :--- | ---: |
| Gate | 60,000,000 |
| `arm64` image (CI run `51025124622`) | 58,733,577 |
| **Headroom** | **1,266,423** |
| of which base image `cc-debian13` `[EMP]` | 38,305,463 |
| our binaries and folders | 20,428,114 |

The `amd64` image is 52,115,224 B.

### 9.2 Measured component growth `[EMP]`

Built for `aarch64-unknown-linux-musl` with the `dist` profile settings. The shipped binary targets glibc, so expect small differences.

| Component | Growth |
| :--- | ---: |
| MP4 demux + mux + TS probe + AVC/AAC builders | +177,728 B |
| Same, with `opt-level = "z"` on `shiguredo_mp4` | +177,392 B |
| Thin MCP | +21,936 B |
| `rmcp` | +1,222,208 B |

### 9.3 Estimate for all of Phase 7 `[EST]`

| Part | Low | High |
| :--- | ---: | ---: |
| MP4, TS, playlist planning, segment engine, AES, DTOs | 0.45 MB | 0.75 MB |
| curl, metered, diagnostics, minisign, receipts, space check, base path, icons, hand-off | 0.20 MB | 0.35 MB |
| `downdeck` additions without `mcp` | 0.03 MB | 0.10 MB |
| **Total (rounded)** | **0.70 MB** | **1.20 MB** |
| **Image** | **59.43 MB** | **59.93 MB** |

**Verdict:** Phase 7 probably fits without `rmcp`, but the high estimate leaves about 66 KB. That is not a safe margin for an estimate of this quality.

### 9.4 The base-image lever `[EMP]`

`base-nossl-debian13` contains 44 fewer files than `cc-debian13`, totalling 12,070,415 B: OpenSSL, `libstdc++`, `libgomp`, `libzstd`, `libz` and `libgcc_s`. It adds none.

| | Bytes |
| :--- | ---: |
| Removed | −12,070,415 |
| Copy back `libgcc_s.so.1` (our binaries, Deno) | +133,768 |
| Copy back `libz.so.1` (`yt-dlp`) | +133,600 |
| **Net** | **−11,803,047** |
| **Image today, with this base** | **46,930,530** |
| **Headroom** | **13,069,470** |

- Our `Dockerfile` already fails the build if a binary links anything beyond the C library and `libgcc_s` `[REPO]`.
- The ELF headers of `yt-dlp_linux_aarch64` list `libz.so.1`; Deno's list `libgcc_s.so.1` `[EMP]`. Dropping `libz` without copying it back would have broken `yt-dlp` in the container.
- CA certificates, the C library and `/etc/passwd` are still present.
- Removing OpenSSL also removes code we never use and would otherwise have to track for security updates.
- **Not verified:** the image has not been built or started on this base (`S7.5`).

### 9.5 Other budgets

| Artifact | Now | Limit | Expected after Phase 7 `[EST]` |
| :--- | ---: | ---: | ---: |
| `downdeck-daemon`, default, Linux x64 | 21,196,792 | 23,000,000 | ≤ 22.3 MB |
| `downdeck-daemon`, remote + web UI | 21,999,096 | 24,000,000 | ≤ 23.1 MB |
| `downdeck` | 6,740,016 | 8,000,000 | ≤ 6.9 MB |
| Largest installer sampled (arm64 `.deb`) | 12,895,728 | 20,000,000 | ≤ 13.6 MB |

---

## 10. Decisions (Architect rulings, 2026-12-22)

| Topic | Ruling |
| :--- | :--- |
| MP4 (`OD-7.1`) | `shiguredo_mp4 =2026.5.0`, behind our splitter and sample-count guard |
| HLS / DASH / TS (`OD-7.1`) | In-house, bounded, fuzzed; `roxmltree` for MPD |
| JavaScript runtime (`OD-7.2`) | Managed Deno on request; user-approved Node `>= 22` or Deno `>= 2.8.1` also accepted |
| Metered detection (`OD-7.3`, option C) | Direct OS calls, daemon only, off by default, unknown means not metered; `block2` on macOS |
| MCP (`OD-7.4`) | Thin server, both protocol generations, read-only by default, not in the container |
| Cookie (`OD-7.5`) | Keep `__Host-` and `Path=/`, optional instance suffix |
| PWA (`OD-7.5`) | Manifest only, no service worker |
| Image (`OD-7.6`) | Change the base to `base-nossl-debian13` plus two libraries; keep the 60 MB gate |

---

## 11. Unverified Items → Spikes

| Spike | Question | Needed before |
| :--- | :--- | :--- |
| `S7.1` | AAC in TS, and packed `.aac` with ID3 timestamps, on real streams | `M7.1` merge |
| `S7.2` | HEVC in TS and fMP4 | `M7.1` merge |
| `S7.3` | DASH `SegmentTemplate`, `SegmentTimeline` and `SegmentBase` on real manifests | `M7.1` merge |
| `S7.4` | Muxer memory for a 5-hour stream (about 2 million samples) | Locking the sample cap |
| `S7.5` | Build, start and health-check the image on the new base; run `yt-dlp` and Deno in it with a `noexec` `/tmp`, with and without `TMPDIR` on the data volume | Anything else in `M7.1` |
| `S7.6` | macOS path monitor through a block, on CI | `M7.3` |
| `S7.7` | NetworkManager change signal versus polling | `M7.3` |
| `S7.8` | Manifest-only installation in Chrome on Android with a self-signed certificate | `M7.4` |
| `S7.9` | A real YouTube download with `yt-dlp` and managed Deno | `M7.2` |
| `S7.10` | Winget policy for unsigned installers; Scoop bucket rules | `M7.5` |

---

## 12. Sources

- crates.io API and crate sources: `shiguredo_mp4`, `shiguredo_m3u8`, `mpeg2ts`, `mpeg2ts-reader`, `m3u8-rs`, `dash-mpd`, `rmcp`, `minisign-verify`, `windows-sys`, `zbus`, `aws-lc-rs`
- [shiguredo/mp4-rs](https://github.com/shiguredo/mp4-rs) · [RustSec advisory-db](https://github.com/rustsec/advisory-db)
- [yt-dlp README and releases](https://github.com/yt-dlp/yt-dlp) · [yt-dlp EJS wiki](https://github.com/yt-dlp/yt-dlp/wiki/EJS) · [Deno releases](https://github.com/denoland/deno/releases) · [QuickJS-NG releases](https://github.com/quickjs-ng/quickjs/releases)
- [Model Context Protocol specification](https://modelcontextprotocol.io/specification)
- [draft-ietf-httpbis-rfc6265bis](https://datatracker.ietf.org/doc/draft-ietf-httpbis-rfc6265bis/)
- [MDN: making PWAs installable](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps/Guides/Making_PWAs_installable)
- [Microsoft: INetworkCostManager](https://learn.microsoft.com/en-us/windows/win32/api/netlistmgr/nn-netlistmgr-inetworkcostmanager) · [NetworkManager D-Bus API](https://networkmanager.dev/docs/api/latest/) · macOS 11.3 SDK header `Network/path.h`
- [Homebrew: Acceptable Casks](https://docs.brew.sh/Acceptable-Casks) · [winget-pkgs](https://github.com/microsoft/winget-pkgs) · [Scoop app manifests](https://github.com/ScoopInstaller/Scoop/wiki/App-Manifests)
- [GoogleContainerTools/distroless](https://github.com/GoogleContainerTools/distroless), registry manifests on `gcr.io`
- Apple HLS example streams (`img_bipbop_adv_example_fmp4`, `img_bipbop_adv_example_ts`)
