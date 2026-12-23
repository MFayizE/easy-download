# Design: Phase 7 — Native Media Engine & v1.1 Category-Killer Pack

> **Status:** LOCKED at Gate 2 (2026-12-22). The Architect approved Gate 1 and ruled on `OD-7.1`–`OD-7.6` (§10). Four refinements, `RF-1`–`RF-4` (§3), are normative. No code has been written. Evidence tags and measurements are in `docs/architecture/12_PHASE_7_NATIVE_MEDIA_AND_UX_RESEARCH.md` ("research" below). Limits marked † are starting values that a spike must confirm; changing one needs a note in `tasks.md`.

## 1. Architecture Overview

```
 extension / desktop / ezdl / web ui
        │  POST /v1/streams/inspect, POST /v1/streams
        ▼
 dm-daemon ── DRM check (dm-postproc, existing) ──► refuse
        │
        ▼
 dm-protocols::stream
   plan      playlist or MPD ► bounded list of segments, one plan per track
   fetch     dm-net (SSRF checks, redirects, header rules) ► one file per segment
   decrypt   aws-lc-rs AES-128-CBC, identity keys only
   demux     guard ► shiguredo_mp4 (fMP4) │ in-house TS / ADTS
   layout    pass 1: metadata only ► exact moov size
   write     pass 2: faststart .mp4 ► OS download mark ► atomic rename

 separate processes:  yt-dlp ─► deno      (sites the native engine cannot handle)
 ezdl mcp (stdio) ─► dm-ipc client ─► local daemon
```

- No new workspace crate. The engine is a module of `dm-protocols`, which already depends on `dm-net`, `dm-storage`, `aws-lc-rs` and `roxmltree`.
- The native engine never starts a process. `yt-dlp` stays on its existing routes. This separation allows the new stream routes a lower access class (§4).
- `shiguredo_mp4` is used only inside `dm-protocols::stream`. CI checks that `dm-cli`, `dm-native-host` and `dm-core` do not depend on it.

## 2. Milestones

### M7.1 — Native media engine

**Scope**
- HLS: master and media playlists, separate audio renditions, `EXT-X-MAP`, byte ranges, AES-128 with key rotation, and discontinuities where the codec configuration is unchanged. Segments may be fMP4, TS or packed `.aac`.
- DASH: static manifests with one period, using `SegmentTemplate`, `SegmentTimeline`, `SegmentList` or `SegmentBase`.
- Output: one video track and one audio track in a faststart `.mp4`. Codecs are copied, never re-encoded.

**Rules**
- Every playlist, key, map and segment URL is resolved against its parent, must be `http` or `https`, and goes through the existing `dm-net` path: address checks at connect time, at most 10 redirects, no HTTPS-to-HTTP downgrade. Cookies and `Authorization` are not sent to a different origin.
- The planner makes its own DRM decision, separately from the existing classifier. If either refuses, the job is refused.
- A guard reads box headers and rejects oversized declared sample counts **before** `shiguredo_mp4` receives a segment.
- Keys are held in memory as `Redacted` values and are never written to SQLite, logs or error messages. After a restart they are fetched again.
- Unsupported input produces a specific error. If `yt-dlp` is installed, the UI offers it. The engine never switches on its own.

**Recovery and disk use**
- Each segment is a separate file in a staging folder beside the target. A finished segment is recorded in the database only after it has been written and synced.
- After a crash, only unfinished segments are downloaded again, and the assembly step restarts from its beginning.
- Segments are kept until the final rename, so a job needs up to about twice its final size. The free-space check accounts for this.

**Limits**

| Limit | Value |
| :--- | ---: |
| Playlist or manifest | 2 MiB |
| Variants | 128 |
| Segments per track | 20,000 |
| One segment | 256 MiB † |
| Init section | 1 MiB |
| Keys per job | 1,024 |
| Samples per segment | 65,536 † |
| Samples per job (about 5 hours at 60 fps plus audio) | 2,000,000 † |
| Parallel segments | existing per-host and global limits |

### M7.2 — `yt-dlp`, Deno and the extension

- `SidecarKind::Deno`, pinned to `v2.9.9` for the first install. The installer downloads the archive, checks its SHA-256 against the release checksum file **and** the GitHub asset digest, then extracts only the single expected file, with a size cap.
- `yt-dlp` is always started with `--no-js-runtimes --js-runtimes <deno or node>:<verified absolute path> --no-remote-components`. The runtime is hashed again immediately before use.
- **Existing runtimes:** `approve_sidecar_path` also accepts a local Deno `>= 2.8.1` or Node `>= 22`. Node is approval-only and has no managed install. Deno wins if both exist. `yt-dlp` starts Node with its permission flag, so scripts are restricted there too.
- **Update:** checking and installing are separate user actions. Versions below the floor (`yt-dlp 2026.07.04`, Deno `2.8.1`) are refused with an offer to update. The previous version is kept for one-click rollback, unless it is below the floor.
- **First-use prompt:** names both tools, their publishers, licenses and download sizes, and starts nothing until accepted.
- **Extension:** `action.setBadgeText` shows the number of streams on the current tab. The existing `!` and `✓` marks take precedence. `Alt+Shift+V` opens the picker. Qualities come from the daemon through the native host, so the extension makes no new requests. No new permission and no content script. Sniffing still requires the optional permission the user already controls.

### M7.3 — Power-user features

- **`dm_protocol::curl::parse_curl_command`** understands the quoting styles browsers produce: POSIX, `$'…'`, and Windows `cmd`. It returns a URL, headers and an optional file name.
  - Input is limited to 64 KiB. Headers go through the existing `validate_request_headers` (at most 32 headers and 16 KiB).
  - It never runs anything, reads a file or changes TLS checks. `-K`, `@file`, request bodies and methods other than `GET` are refused. `-k` and `-x` are ignored with a visible warning. `-o` and `-u` follow `RF-1`.
  - The CLI reads from stdin (`ezdl add --curl -`), because command-line arguments are visible to other processes and appear in shell history.
- **Add dialog:** five recent folders and a header editor. The request format already supports headers. `Host`, `Content-Length`, `Transfer-Encoding` and connection-level headers are refused.
- **"Why is this slow?"** returns one primary cause with the numbers behind it: your speed limit, the server's limit per connection, server throttling, disk, metered pause, retries, or too few peers. If the evidence is not clear, it says so.
- **Metered networks:** off by default. The daemon pauses running jobs and records the reason. On an unmetered network it resumes only the jobs it paused itself. A manual pause always wins, across restarts too. Unknown means not metered. The desktop app suggests the setting once. macOS uses `block2 0.6.2`, only on that platform and only in the daemon (`OD-7.3`).

### M7.4 — Remote and AI

- **`--base-path /ezdl`** is validated at start. The prefix is removed before routing, so the policy table and its completeness test do not change. A request without the prefix receives `404`; the bare prefix is redirected to its final slash. The Web UI switches to relative URLs, which also work behind proxies that remove the prefix.
- **Installable Web UI:** a static manifest, two icons, `manifest-src 'self'`, and login field attributes that password managers recognise. No service worker.
- **Hand-off:** the desktop asks the local daemon, which contacts the saved remote daemon.
  - The remote API key is stored in the OS keychain. TLS and header consent follow `RF-3`.
  - The daemon reuses the existing `dm-ipc` remote client. Enabling it adds 0 crates to the default daemon `[EMP]`.
  - Only the URL, file name and checksum are sent by default.
  - The local job is marked as handed off only after the remote accepts it. An idempotency key prevents duplicates. The remote starts from the beginning.
- **`ezdl mcp`** is a `dm-cli` feature, on in the released CLI and off in the container.

| Mode | Tools |
| :--- | :--- |
| Default | `list_downloads`, `get_download`, `search_history`, `diagnose_download` |
| `--allow-write` | adds `add_download`, `pause_download`, `resume_download` |
| Never | delete, cancel, settings, hooks, sidecars, vault, plugins, remotes, power, custom headers |

  Results omit query strings, user information in URLs, and headers. `add_download` is rate-limited, writes only below the configured download folder, cannot reach private networks, and can be limited with `--allow-host`. The limit also covers redirects, through a new optional `allowed_hosts` field on the enqueue request.

### M7.5 — Trust and distribution

- **minisign:** the existing verify request gains an optional signature check. A `.minisig` file found beside a download is reported as "present, not verified" until the user approves a key. A failed check marks the job as failed, and the file is not opened or extracted.
- **Receipt:** opt-in export signed with a per-installation Ed25519 key. It contains the hashes, size, time, version, signature result, and the source URL without its query. The UI describes it as "detects later changes", not as proof of origin.
- **Free-space check:** compares the archive's declared sizes with free space before extraction. Declared sizes are untrusted, so the existing extraction limits stay in force.
- **`overflow_dir`:** used when a new job will not fit on the main volume. The choice is made before the download starts and is shown to the user. Remote callers remain inside `--remote-dest-root`.
- **Manifests:** `release.yml` generates Winget, Scoop, Homebrew-tap and AUR files from the real artifact hashes, validates them and attaches them to the workflow run.

### M7.6 — Exit

End-to-end and Playwright suites, the security exit suite, all 20 fuzz targets, a six-target `release.yml` dry run, `docs/benchmarks/phase-7-native-media-baseline.md`, and `openspec-verify-change`.

## 3. Locked Refinements `RF-1`–`RF-4` (normative)

| ID | Rule | Specs |
| :--- | :--- | :--- |
| **RF-1** Pasted `curl` commands | `-o` is a **plain file name only**. A value with a separator, `..`, a drive prefix, a stream colon or a reserved name is refused, not shortened to its last part; an accepted name goes through `SafeDestPath`. `--output-dir` is refused. `-u` is refused, and its value never appears in a message or log. | `curl-command-import` |
| **RF-2** Remote stream requests | `allow_private_network` is forced to `false`; `proxy` is refused; the folder and staging data stay inside `--remote-dest-root`; the space check allows for twice the media size; headers pass `validate_request_headers`. | `remote-daemon-and-auth` |
| **RF-3** Hand-off | HTTPS only, verified by `rustls-platform-verifier` or by the P7 `PinnedLeafCertVerifier` (`pin_sha256`). No plaintext and no skip-verify option, for private addresses too. Headers and cookies are sent only with `send_headers: true` on that request; the default is `false` and the choice is never saved. | `remote-handoff` |
| **RF-4** `yt-dlp` in the container | `S7.5` runs `yt-dlp` and Deno with `/tmp` mounted `noexec`, with and without `TMPDIR` on the data volume, and records all results. If needed, the daemon gives `yt-dlp` a private `0700` temporary folder on the data volume. | `container-and-systemd-packaging` |

**Why `-u` is refused** (`RF-1` allowed refusing or redacting): a stored credential already covers this need, and refusing leaves no plaintext password to handle.

## 4. Additive `/v1` Routes

The policy table grows from 58 to 72 rows. No existing row changes.

| Method and route | `RouteClass` | Why |
| :--- | :--- | :--- |
| `POST /v1/streams/inspect` | `Control` | Fetches a URL supplied by the caller |
| `POST /v1/streams` | `Control` | Same power as `POST /v1/downloads`; starts no process |
| `POST /v1/sidecars/{name}/check-update` | `LocalOnly` | Belongs with sidecar installation |
| `POST /v1/sidecars/{name}/rollback` | `LocalOnly` | Same |
| `GET /v1/downloads/{id}/diagnostics` | `Read` | Numbers about a visible job |
| `GET /v1/folders/recent` | `Read` | Remote callers see only folders inside `--remote-dest-root` |
| `GET /v1/downloads/{id}/receipt` | `Read` | Source URL without its query |
| `GET /v1/signing-keys` | `LocalOnly` | Trust decision for this machine |
| `POST /v1/signing-keys` | `LocalOnly` | Same |
| `DELETE /v1/signing-keys/{id}` | `LocalOnly` | Same |
| `GET /v1/remotes` | `LocalOnly` | Names other machines |
| `POST /v1/remotes` | `LocalOnly` | Stores a credential |
| `DELETE /v1/remotes/{id}` | `LocalOnly` | Same |
| `POST /v1/downloads/{id}/handoff` | `LocalOnly` | Uses a stored credential |

- `/v1/media/inspect` and `/v1/media/enqueue` stay `Admin`, because they start `yt-dlp`.
- The metered policy and `overflow_dir` are optional fields on existing `Admin` settings routes. Metered status is an optional field in `GET /v1/stats`. Settings types reject unknown fields, so clients send a new field only when the user changes it.
- `--remote-dest-root` applies to `POST /v1/streams`.

## 5. ADRs (`ACCEPTED`)

| ADR | Decision | Main rejected alternatives |
| :--- | :--- | :--- |
| **ADR-034** Native stream engine | `shiguredo_mp4 =2026.5.0` behind a splitter and guard; in-house HLS, DASH and TS; two-pass faststart layout | `shiguredo_m3u8` canary, `mpeg2ts-reader`, `mpeg2ts`, `dash-mpd`, linking FFmpeg |
| **ADR-035** JavaScript runtime and sidecar updates | Managed Deno, or a user-approved Deno or Node; explicit path; checksum plus GitHub digest; version floor; rollback; no silent updates | QuickJS-NG, system Node, bundling |
| **ADR-036** Metered networks and diagnostics | Direct OS calls behind a `dm-platform` feature used only by the daemon; opt-in; unknown means unmetered; `block2` on macOS only | WinRT through `windows`, on by default, hand-built Objective-C blocks |
| **ADR-037** MCP server | Thin stdio server for both protocol generations; tools limited in our process; excluded from the container | `rmcp`, HTTP transport |
| **ADR-038** Sub-path hosting, PWA and hand-off | Prefix removed before routing; `__Host-` cookie kept; manifest only; hand-off through the local daemon | Nested router, `__Secure-` cookie, service worker |
| **ADR-039** Provenance, distribution and size budget | minisign with existing crypto; signed receipts; generated manifests; new container base; per-milestone budgets | `minisign-verify`, unsigned receipts, raising the 60 MB gate |

## 6. Threat Model Additions

| ID | Threat | Mitigation | Gate |
| :--- | :--- | :--- | :--- |
| **T44** | A playlist points at internal addresses, or draws credentials to another host | All URLs use the `dm-net` checks; `http`/`https` only; credentials dropped across origins; `RF-2` for remote callers | SSRF, DNS-rebinding and redirect tests for playlist, key, map and segment URLs |
| **T45** | A tiny playlist or segment exhausts memory, CPU or disk | Limits in §2; sample-count guard before the crate; checked arithmetic | `fuzz_hls_segment_plan`, `fuzz_mp4_fmp4_demux`; the 112-byte case as a memory-limited regression test |
| **T46** | DRM boundary eroded, or clear keys leaked | Two independent refusals; `Redacted` keys; keys never stored | Refusal test for each DRM signal; scan of logs and database for a known key |
| **T47** | Tampered, downgraded or planted sidecar | Two hash sources; version floor; absolute path; single-file extraction; hash before use | Tampered archive, path traversal, old version, and planted `deno.exe` tests |
| **T48** | A pasted `curl` command reads files, weakens TLS or leaks secrets | Allow-list of options; nothing executed or read; plain file name only; `-u` refused; stdin input; redacted errors | `fuzz_curl_parser`; tests for `@file`, `-K`, `-k`, `-o`, `-u` |
| **T49** | Text in a web page or file name steers an AI assistant into misusing `ezdl mcp` | Read-only default; short tool list; cleaned output; rate limit; host allow-list; no headers | Tool-list snapshot; forbidden-tool, output-cleaning and rate-limit tests |
| **T50** | Base path bypasses the policy; cookie overwritten from a sibling domain; hand-off leaks credentials | Prefix removed once, before policy; encoded and dotted prefixes refused; `__Host-` cookie; verified HTTPS and per-hand-off consent (`RF-3`) | Path-confusion matrix over all rows (`68` at `M7.4`, `72` at `M7.5`); cookie tests; hand-off request snapshot |
| **T51** | False assurance from a signature, receipt or package manifest | User-approved keys only; careful wording; hashes taken from the built files | Unknown-key, wrong-key and edited-receipt tests; manifest hash comparison |

**Accepted limits**
- `yt-dlp` runs with the user's rights and makes its own network requests. The daemon cannot check its redirects.
- An AI assistant that also has a shell can bypass `ezdl mcp`. The server limits only what goes through it.
- Apps that share an origin with the Web UI can act as the user. The documentation recommends a dedicated hostname.
- A local attacker with the user's rights can use the receipt-signing key.

## 7. Fuzz Targets (17 → 20)

| Target | Covers |
| :--- | :--- |
| `fuzz_hls_segment_plan` | Playlist and MPD to segment plan, URL resolution, ranges, limits |
| `fuzz_mp4_fmp4_demux` | Splitter, guard and `shiguredo_mp4`; also TS and ADTS input. Runs with a memory limit |
| `fuzz_curl_parser` | All quoting styles and options |

One target covers both container formats, which keeps the total at 20. The first input byte selects the format, and the seed corpus contains both.

## 8. SLOs and Budgets

| Metric | Target |
| :--- | ---: |
| Plan a 2 MiB playlist | `< 50 ms` † |
| Segment throughput, local server, compared with a plain HTTP download | `>= 90 %` † |
| Assembly speed (`OD-7.1`) | `>= 150 MB/s` |
| Frames in output compared with source | 100 % |
| Audio/video offset at the end | `<= 40 ms` |
| Faststart output | 100 % |
| Extra memory, 2-hour stream | `<= 96 MB` † |
| Data downloaded again after a crash | unfinished segments only |
| Diagnostics response, p95 | `< 50 ms` |
| Reaction to a metered network | `<= 35 s` |
| `ezdl mcp` first response | `< 200 ms` † |
| Idle daemon memory | `< 25 MB` (unchanged) |

**Approved exception (`OD-7.1`):** the 50 ms completion SLO does not apply to native media jobs. They show a "Finalizing" state with progress, governed by the assembly-speed target.

**`arm64` image growth per milestone** (a CI regression limit, measured from the first image on the new base):

| `M7.1` | `M7.2` | `M7.3` | `M7.4` | `M7.5` | Total |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 600 KB | 80 KB | 170 KB | 150 KB | 150 KB | **1,150 KB**, raised to **1,500 KB** |

**Ruling after `M7.5`:** the Architect raised the total from `1,150 KB` (`48,154,871 B`) to `1,500 KB`, so the `arm64` image may have at most **`48,504,871 B`** in Phase 7. The extra `350 KB` covers the six post-download steps of Phase 4 (`PostProcessor::run`): nothing called them before `M7.5`, so the linker had left them out of the daemon. All other limits stay: images `60,000,000 B`, default daemon `23,000,000 B`, `ezdl` `8,000,000 B`, installers `< 20,000,000 B` and at most `1,000,000 B` of growth.

After the base change, about 11.9 MB stays free under the 60,000,000 B gate, which does not change. Binary limits do not change either (research §9.5).

**Installer growth.** The existing spec limits growth to 0.05 MB per phase, which a new media engine cannot meet. The Phase 7 delta sets **1,000,000 B** for this phase only. The absolute `< 20,000,000 B` limit stays. This value follows from the approved engine but was not itself part of an `OD` ruling.

## 9. Boundary Checks and Order of Work

**New CI checks (added in the milestone that needs them)**
1. The default Linux daemon list equals the approved 371 crates. macOS may add `block2`, `objc2` and `objc2-encode`.
2. `shiguredo_mp4` is absent from `dm-core`, `dm-cli` and `dm-native-host`.
3. `zbus`, `block2` and the metered feature are absent from `ezdl` and the native host.
4. The container `ezdl` is built without `mcp`.
5. All 72 policy rows are covered, with and without `--base-path`.
6. `W-8` expects exactly one added directive. `W-1`–`W-9` and `R-1`–`R-14` otherwise stay as they are.

**Order:** `S7.5` (base image) comes first, because it decides the size budget. `S7.1`–`S7.4` also run inside `M7.1`. The remaining spikes run at the start of their milestone (research §11).

## 10. Locked Decisions (Architect rulings, 2026-12-22)

| ID | Ruling |
| :--- | :--- |
| **OD-7.1** Media crates and baseline | **A.** `shiguredo_mp4 =2026.5.0` behind the box splitter, sample-count guard and two-pass layout. In-house HLS, DASH and TS. Linux baseline 370 → 371 crates. Assembly at `>= 150 MB/s` replaces the 50 ms completion SLO for stream jobs. |
| **OD-7.2** JavaScript runtime | **A.** Managed Deno `v2.9.9`, minimum `2.8.1`, after an explicit prompt; checksum file plus GitHub digest; one file extracted; explicit runtime path. User-approved local Node `>= 22` or Deno `>= 2.8.1` also works. |
| **OD-7.3** Metered networks | **C.** Off by default, one suggestion, unknown means not metered. `block2 0.6.2` on macOS only, behind the daemon-only `metered` feature. |
| **OD-7.4** MCP | **A.** Thin stdio server for `2025-11-25` and `2026-07-28`; read-only unless `--allow-write`; not in the container. |
| **OD-7.5** Cookie and PWA | **A.** `__Host-` with `Path=/` and an optional instance suffix. Manifest only, no service worker, `manifest-src 'self'` in both the daemon and `W-8`, password-manager attributes on sign-in. |
| **OD-7.6** Image budget | **A.** `S7.5` first: digest-pinned `base-nossl-debian13:nonroot` plus `libgcc_s.so.1` and `libz.so.1`. The 60 MB gate stays. |
| **Defaults** | `parse_curl_command` in `dm-protocol`; stream routes are `Control`; `M7.5` publishes nothing. |

**Note on `OD-7.3`:** `block2 0.6.2` requires `objc2`, which requires `objc2-encode`. The macOS daemon therefore gains **three** crates, all MIT, without C code or known advisories. Linux and Windows gain none, and the image is unaffected.
