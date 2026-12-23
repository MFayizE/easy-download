# Phase 7 Empirical Baseline — Native Media Engine and Sidecars (Milestones 7.1–7.6)

> **Status:** Phase 7 is signed off and archived (2026-12-23). Milestone 7.1 engine measured: `S7.1`–`S7.5`, fetch throughput and the end-to-end decode. Milestone 7.2: `S7.9` and the `T47` check (§7). Milestone 7.3: `S7.6`, `S7.7`, speed limit, diagnostics and fuzzing (§8). Milestone 7.4a: `S7.8`, the Web UI below a path (§9). Milestone 7.4b: `ezdl mcp` and hand-off (§10). Milestone 7.5: `S7.10`, provenance and the CI cache (§11). Milestone 7.6: the exit summary (§12). Figures marked "local" are from a Windows 11 development host; the targets are judged on the CI runner (§6). All local paths are redacted.

---

## 1. `S7.5` — Container base image and sidecars under `noexec` `/tmp`

### 1.1 Base image

`docker/Dockerfile` now uses `gcr.io/distroless/base-nossl-debian13:nonroot` and copies `libgcc_s.so.1` and `libz.so.1` from a pinned `cc-debian13` image, with the dpkg status entries (`libgcc-s1`, `gcc-14-base`, `zlib1g`) and the license files. Digests were resolved live on 2026-12-22 (multi-arch index digests):

| Image | Digest | Role |
| :--- | :--- | :--- |
| `distroless/base-nossl-debian13:nonroot` | `sha256:a6d287ece9070d33e24682f426e24c95f3ee30ca5a5ffc0826d6be87aba0441b` | runtime base |
| `distroless/cc-debian13:nonroot` | `sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd` | source of the two libraries |

The image holds **0** `libssl`, `libcrypto` or `libstdc++` files. Package versions recorded in the image: `libgcc-s1 14.2.0-19`, `zlib1g 1:1.3.dfsg+really1.3.1-1+deb13u1`.

### 1.2 Sidecars in the hardened container

`bash docker/check-runtime-image.sh <image> <arch>` runs the official `yt-dlp` 2026.12.12 and Deno 2.9.9 builds (SHA-256 pinned in the script) from the data volume with `--read-only --cap-drop=ALL --security-opt=no-new-privileges:true --tmpfs /tmp:size=64m,noexec,nosuid,nodev --user 65532:65532`.

| Case | `linux/amd64` | `linux/arm64` |
| :--- | :--- | :--- |
| `yt-dlp --version`, no `TMPDIR` | **exit 255**: `[PYI-1:ERROR] Failed to extract libcrypto.so.3: decompression resulted in return code -1!` | **exit 255**, same message |
| `yt-dlp --version`, `TMPDIR` on the data volume | exit 0 | exit 0 |
| `deno --version`, no `TMPDIR` | exit 0 | exit 0 |
| `deno --version`, `TMPDIR` on the data volume | exit 0 | exit 0 |

**Recommended setting:** keep `/tmp` `noexec`; give the container `TMPDIR` on the data volume when it runs `yt-dlp` (`docs/deployment/docker-and-systemd.md`). The daemon's own private temporary folder for `yt-dlp` is therefore needed (task 2.4, `M7.2`).

Local run: Windows 11 host, Docker Desktop, images made of the real runtime stages without the Rust binaries; `arm64` under QEMU. CI `container-ci` repeats the checks natively on both architectures with the full image.

### 1.3 Native CI results with the full image

CI run `51083155170` (commit `19b7676`), jobs `container-ci` on `ubuntu-latest` and `ubuntu-24.04-arm`. These sizes are the **`M7.1` image baseline**: `arm64` may grow by at most 600 KB over it in `M7.1`.

| Measurement | `linux/amd64` | `linux/arm64` | Budget |
| :--- | ---: | ---: | :--- |
| Unpacked size (sum of file sizes) | **`40,165,945 B`** | **`47,004,871 B`** | `<= 60,000,000 B` |
| Change from `cc-debian13` (Phase 6, §2.11) | `-11,949,279 B` | `-11,728,706 B` | — |
| `HEALTHCHECK` | healthy | healthy | healthy |
| `/v1/health` anonymous / Bearer | `401` / `200` | `401` / `200` | `401` / `200` |
| Idle container memory | `22.90 MiB` | `22.85 MiB` | `< 30 MiB` |
| `SIGTERM` to exit `0` | `139 ms` | `135 ms` | `< 2 s` |

The four sidecar cases of §1.2 gave the same outcomes natively on both architectures.

---

## 2. `S7.1`–`S7.3` — Real streams through the engine

The engine (`crates/dm-protocols/src/stream/`) saved public test streams, cut to their first segments, on 2026-12-22. Each output has its `moov` box before `mdat`. Each was then played to the end in headless Chrome `159.0.8154.110` with `0` corrupted frames. Host: Windows 11.

| Spike | Source | Input layout | Output |
| :--- | :--- | :--- | :--- |
| `S7.1` | Apple `img_bipbop_adv_example_ts` | TS video (H.264) + packed `.aac` audio with ID3 timestamps | `1,080` of `1,080` video frames, `843` audio frames |
| `S7.1` | Apple `bipbop_16x9` | TS, H.264 and AAC in the same segments | `897` video, `644` audio frames, `29.9 s` |
| `S7.1` | Mux `x36xhzz` | TS, H.264 and AAC | `1,800` video, `1,292` audio frames, `30.0 s` |
| `S7.2` | Apple `bipbop_adv_example_hevc`, `hvc1.2.4.L123.B0` (1080p, 10-bit) | fMP4 HEVC + AAC | `1,419` video, `1,125` audio frames |
| `S7.2` | The video of the previous row, repacketized as TS | TS HEVC + the source's AAC rendition | `1,419` of `1,419` frames; every sample byte-identical to the source |
| `S7.3` | DASH-IF `bbb_30fps` (Akamai) | `SegmentTemplate` with `$Number$`, 4K | `480` video, `376` audio frames |
| `S7.3` | DASH-IF `testpic_2s` (livesim2) | `SegmentTemplate`, `1,800` segments per track | `240` video, `375` audio frames |
| `S7.3` | Shaka `angel-one` | `SegmentBase` with `sidx` byte ranges | `488` video, `750` audio frames |
| `S7.3` | Unified Streaming `tears-of-steel` | `SegmentTemplate` with `SegmentTimeline` | `384` video, `750` audio frames |
| — | Apple `img_bipbop_adv_example_fmp4` | `EXT-X-MAP` + `EXT-X-BYTERANGE` | same frame counts and seek-point pictures as the TS form of the source |

Notes:

- **Two faults in the first run, both fixed and covered by `packager_quirks_are_handled`.** (a) Three DASH streams failed to mux: their `avcC` boxes use a High profile without the trailing chroma and bit-depth fields. The engine now fills them from the SPS. (b) Apple's HEVC example failed to demux: every variant also carries a closed-caption track (`clcp`) that the MP4 library does not list. The engine now turns fragments of tracks that are not audio or video into `free` boxes.
- **No public HEVC-in-TS stream was found.** The row above is real HEVC data in a TS wrapper made for this spike.
- **Chrome limit, not an output fault:** a video-only HEVC file crashed the headless Chrome tab. The fMP4 row's output does the same once its audio track is removed, and both play with audio.
- `SegmentList` was not found on a public stream; it is covered by unit tests only.

---

## 3. `S7.4` — Assembly speed and memory

`crates/dm-protocols/tests/stream_assembly_bench.rs` (ignored by default) assembles synthetic `fMP4` segments of 6 s (360 video and 281 audio samples, about 4 Mbit/s) while hashing the output with SHA-256. SHA-256 is slower than the daemon's BLAKE3.

| Case | Output | Time (both passes) | Speed | Peak memory growth |
| :--- | ---: | ---: | ---: | ---: |
| 2 h, output discarded | `3,671,980,334 B` | `19.1 s` | `192 MB/s` | `84,746,240 B` |
| 2 h, output written to disk | `3,671,980,334 B` | `46.8 s` / `58.7 s` | `78` / `63 MB/s` | `84,574,208 B` / `84,549,632 B` |
| 5 h (about 1.9 million samples), output discarded, no hashing | `9,180,230,138 B` | `8.3 s` | `1,108 MB/s` | `219,099,136 B` |

- Memory for two hours is within the `96 MB` target.
- The disk rows do **not** meet `150 MB/s`, and cannot on this host: the same drive writes a plain `3.6 GB` file at only `101 MB/s`. The target is defined on the CI reference machine, where the disk row runs.
- **Sample cap (`S7.4`):** at the `2,000,000`-sample job limit, assembly needs about `220 MB`. The cap stays.
- **Sample-count guard:** the `112`-byte segment that declares `12,000,000` samples grew peak memory by `2,859,008 B`. With the guard switched off, the same test grew it by `1,553,825,792 B` and failed.

---

## 4. Fetch throughput (task 1.11)

`throughput_is_close_to_a_plain_download` (`crates/dm-daemon/tests/m71_streams.rs`, ignored by default) downloads the same `256,224,000` bytes from one local server through a real release daemon: as one file with byte ranges, and as a stream of `40` segments. Time is taken until all bytes are down, so assembly and verification are not counted. Median of three, local:

| Path | Speed |
| :--- | ---: |
| Plain ranged download | `42 MB/s` |
| Stream segments, each synced and recorded | `319 MB/s` |

The target of at least `90 %` is met. The plain path is unusually slow on this host and the reason was not investigated, so this ratio does **not** show that stream fetching is faster in general. The CI figure is in §6.

---

## 5. End to end, with no sidecar (task 1.14)

`apps/web/e2e/streams.mjs` starts a daemon with an empty `PATH`, saves a stream with `ezdl stream add --wait`, and plays the result in Playwright's headless Chromium: it must load, seek to three places, reach the end, show `0` corrupted frames and decode sound. Local runs (Chromium `161.0.8219.4`):

| Input | Output |
| :--- | :--- |
| Apple `img_bipbop_adv_example_fmp4`, first 3 segments, separate audio | `960` wide, `18.06 s` |
| Muxed `fMP4` recorded by Chrome's `MediaRecorder` | `320` wide, `6.52 s` |

The CI job generates its own `AES-128` transport-stream and `fMP4` fixtures with `ffmpeg`, which only the test script runs.

**Known limit:** an init section whose `esds` box leaves out the `SLConfigDescriptor` is refused (`unreadable init section`). Chrome's `MediaRecorder` writes such a box, so its raw output cannot be saved; the second row above was run with the three missing bytes added to the fixture. The MP4 library requires the descriptor, as ISO/IEC 14496-1 does. `ffmpeg` and Apple packagers write it.

---

## 6. CI figures, judged against the targets

GitHub-hosted runners, CI run `51138989416` (commit `415deb8`), release builds.

| Measurement | Result | Target |
| :--- | ---: | :--- |
| Assembly, 2 h, `3,671,980,334 B` written to disk | `704 MB/s` | `>= 150 MB/s` |
| Peak memory growth of that assembly | `89,407,488 B` | `<= 96 MB` |
| Fetch: stream / plain download | `416` / `442 MB/s` = `94 %` | `>= 90 %` |
| `arm64` image, unpacked | `47,463,751 B` (`+458,880 B` over §1.3) | growth `<= 600 KB`, total `<= 60,000,000 B` |
| `amd64` image, unpacked | `40,596,665 B` (`+430,720 B`) | total `<= 60,000,000 B` |
| Default `ezdl-daemon` (`dist`) | `21,654,776 B` | `<= 23,000,000 B` |
| Idle container memory, `arm64` / `amd64` | `22.73` / `22.74 MiB` | `< 30 MiB` |
| `AES-128` TS fixture in headless Chromium | `12.08 s`, `0` corrupted frames, sound decoded | `0` corrupted |
| `fMP4` fixture in headless Chromium | `12.07 s`, `0` corrupted frames, sound decoded | `0` corrupted |

**Two targets failed first and were fixed, not relaxed:**

- **Image growth.** The first version (`7f4f2f5`) grew the `arm64` image by `721,024 B`. Compiling the stream engine for size gave `655,488 B`; doing the same for `dm-ipc`, `dm-db` and `dm-protocol` gave the figure above. History search over 50,000 rows stays at `6.70 ms` p95 (local, limit `50 ms`).
- **Fetch throughput.** It measured `96 %`, `92 %` and then `87 %` on successive runs. A segment kept its connection while it was synced, and records were written one at a time. The connection is now released when the response has arrived (`415deb8`). The margin over `90 %` is small, and runners differ in speed.

**Fuzzing:** run `51118635495` (commit `7f4f2f5`) ran both new targets for 10 minutes each under `-rss_limit_mb=512` on a CI runner, with no finding: `fuzz_hls_segment_plan` `7,125,223` executions (peak `318 MB`) and `fuzz_mp4_fmp4_demux` `7,790,644` executions (peak `453 MB`). The development host has no `cargo-fuzz`; there the same target bodies replay the seeds and `proptest` mutations on stable Rust.

---

## 7. Milestone 7.2 — `S7.9` and the `T47` check

Manual checks on 2026-12-23, Windows 11 x64, with a real `ezdl-daemon` build, its own data directory and the official programs. They are not CI jobs. Each download ran once, so the times show the order of magnitude only.

### 7.1 Installs and updates

| Step | Result |
| :--- | :--- |
| Install `yt-dlp` (latest) | `2026.12.12`, `5.5 s`, SHA-256 `4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6` |
| Install Deno (pinned) | `2.9.9`, `16.8 s`, SHA-256 of `deno.exe` `0c4af03c7512cd49fb3133539a75d4df13359ea4dc60fbf0029c8303ec061b88` |
| Check Deno for an update | `2.9.10` available, nothing installed |
| Update, then roll back | `2.9.10`, then `2.9.9` again |

Release files: Deno `2.9.9` archives are `39.7`–`44.4 MB` for the six targets and `84.1`–`102.6 MB` unpacked; `yt-dlp` `2026.12.12` is `22.9`–`41.4 MB`. The Windows checksum file for Deno is `Get-FileHash` text with CRLF line ends, and its hashes equal the GitHub digests.

### 7.2 `S7.9` — one real YouTube video

Video `jNQXAC9IVRw`, format `b[ext=mp4]/bv[ext=mp4]`, through `POST /v1/media/enqueue`:

| JavaScript runtime | Outcome | Size | Time |
| :--- | :--- | ---: | ---: |
| Managed Deno `2.9.9` | completed | `629,172 B` | `17.1 s` |
| Approved local Node `22.17.0` | completed | `629,172 B` | `13.6 s` |
| None | completed, but only a smaller format was offered | `223,779 B` | `5.4 s` |

No temporary `yt-dlp` folder was left after any run. The result says nothing about other videos or later changes at the site.

### 7.3 `T47` — planted `deno.exe` with the real `yt-dlp`

`yt-dlp` `2026.12.12` was started in a folder that holds a planted `deno.exe`:

| Arguments | Runtime `yt-dlp` reports |
| :--- | :--- |
| none (its default search) | `deno-unknown (unsupported)`: it found the planted file |
| ours: `--no-js-runtimes --js-runtimes deno:<absolute path> --no-remote-components` | `deno-2.9.9`, then `[jsc:deno] Solving JS challenges using deno` |
| the same with `--js-runtimes` before `--no-js-runtimes` | `none (disabled)` |
| no runtime installed: `--no-js-runtimes --no-remote-components` | `none (disabled)`, with a warning that no runtime was found |

The first row shows that the threat is real, and the third that the order of the arguments matters. The automated tests check the order.

---

## 8. Milestone 7.3 — metered connections, speed limit and diagnostics

### 8.1 `S7.6` — macOS path monitor

The live probe in the `Test Matrix (macos-15)` job (Apple silicon) answered:

| Question | Answer | Time |
| :--- | :--- | ---: |
| first, starts the `nw_path_monitor_t` | `Unmetered` | `2.28 ms` |
| later, reads the last update | `Unmetered` | `1.5`–`6 µs` |

**Decision:** `Network.framework` through `block2 0.6.2`, with one monitor for the life of the daemon. `objc2-exception-helper` is absent on both macOS targets; a CI gate checks it.

### 8.2 `S7.7` — NetworkManager: change signal or polling

Measured with NetworkManager `1.46.0` in a temporary Ubuntu 24.04 container, with the test binary of `dm-platform` and a dummy interface as the default connection:

| Situation | Answer | Time (first / later question) |
| :--- | :--- | ---: |
| no system bus | `Unavailable` | `0.4` / `0.1 ms` |
| bus without NetworkManager | `Unavailable` | `3.3` / `3.6 ms` |
| NetworkManager, nothing connected | `Undefined` | `1.9` / `0.7 ms` |
| `connection.metered yes` | `Metered` | `1.4` / `0.6 ms` |
| `connection.metered no` | `Unmetered` | `1.5` / `0.7 ms` |
| `connection.metered` automatic | `Unmetered` | `1.4` / `0.8 ms` |
| NetworkManager stopped again | `Unavailable` | `1.2` / `0.9 ms` |

NetworkManager also sent a `PropertiesChanged` signal `0.15 s` after a change. **Decision: polling.** A read costs less than `4 ms`, so one read every `15 s` is free in practice and stays inside the promised `35 s`. A signal would need the same read at the start and after every restart of the service, and a second way for the state to go wrong.

On Windows 11, `INetworkCostManager::GetCost` answered `Unmetered` in `5`–`11 ms` (local, and in CI on `windows-11-arm`).

Windows Server 2025 has the network list manager, but no `INetworkCostManager`: it has no Data Usage service (`DusmSvc`). The answer there is `Unavailable` in `1.4`–`3.2 ms`, and the daemon never pauses. A system without NetworkManager, like the Linux runners, behaves the same way.

### 8.3 Shared speed limit

Local, debug build, against a server without a limit of its own:

| Case | Result |
| :--- | :--- |
| `8 MiB` over several connections at `524,288 B/s` | `15.98 s`; the ideal is `16.00 s` |
| native stream at `524,288 B/s` | `529,195 B/s` |
| limit removed during a transfer | takes effect at once |
| `4 MiB` without a limit | `0.15 s` |

### 8.4 Cost of the diagnostics

Local, debug build, `16` active downloads: `p50 669 µs`, `p95 894.7 µs`, maximum `1.67 ms`, with `0` extra requests to the servers. The limit is `50 ms`.

Asking about all `16` downloads once a second did not slow the transfers: in two runs the measured difference was below `0.4 %` and in favour of the polled windows, which is noise. The limit is `1 %`.

Release build in CI (`ubuntu-latest`): `p50 220.6 µs`, **`p95 279.1 µs`**, maximum `653.7 µs`. With `16` transfers, `16.00 MiB/s` without and `16.00 MiB/s` with one question per download and second (`+0.03 %` loss).

### 8.5 Image size

The first build of this milestone was `458,752 B` larger than `M7.2` on `arm64`; `170 KB` are allowed. About `112 KB` of code came from `zbus` and `100 KB` from the client. `zbus` with its helpers and `clap_builder` are now built with `opt-level = "s"`; neither has a hot loop. File sizes inside the `arm64` image:

| File | `M7.2` | `M7.3` first | `M7.3` |
| :--- | ---: | ---: | ---: |
| `ezdl-daemon` (`remote,web-ui`) | `18,653,800` | `18,981,480` | `18,719,336` |
| `ezdl` (thin) | `2,233,480` | `2,364,552` | `2,299,016` |
| Whole image | `47,463,751` | `47,922,503` | **`47,594,823`** (`+131,072`) |

The linker aligns segments to `64 KiB` on `arm64`, so these sizes change in steps of `65,536 B`.

A setting for `dm-cli` itself does not work: when a package that has a program gets its own profile settings, Cargo `1.100.1` leaves the symbols in the program (`strip = "debuginfo"` instead of `"symbols"`), which added `570 KB`. CI now refuses a shipped program with a symbol table.

### 8.6 Fuzzing

`fuzz_curl_parser` ran for `601 s` in run `51243531279`: `5,766,122` executions, `3,367` corpus entries, no finding. A second run found that a refused header name of any length was repeated in the error message. The message now shows at most `64` characters of it, and the input is a seed.

The first run was also the first one of ten minutes for every target, and it found two older defects:

* `fuzz_remote_auth_header`: `parse_key` cut a key between the bytes of one character. The key in the body of `POST /v1/auth/session` is any text, so anybody who reached the port of a daemon with remote access could end it before login; shipped builds abort on a panic. Fixed, with a test over HTTP.
* `fuzz_torrent_bencode`: `librqbit-bencode` does not check that a number fits its type. Shipped builds wrapped around and stayed within bounds. Such data is now refused for `.torrent` files, tracker answers and peer messages.

`fuzz_checksum_file` and `fuzz_cookie_header` did not start, because their dictionaries used `\n`, `\r` and `\t`, which libFuzzer does not know. The `fuzz-compile` job now checks the syntax of every dictionary.

After these fixes the other `19` targets ran for ten minutes each without a finding (run `51247220546`).

---

## 9. Milestone 7.4a — base path and installable Web UI

### 9.1 `S7.8` — the Web UI at `/` and behind two kinds of proxy

`apps/web/e2e/run.mjs` starts three real daemons over HTTPS with their own certificates and runs the whole browser suite against each. The proxy (`e2e/proxy.mjs`) forwards HTTP and WebSocket and rewrites no header, cookie, redirect or body. It also records every request outside `/ezdl/`; one such request fails the run.

| | `/` | `/ezdl/`, proxy keeps the prefix | `/ezdl/`, proxy removes it |
| :--- | :--- | :--- | :--- |
| Daemon option | none | `--base-path /ezdl` | none |
| Chromium | passed | passed | passed |
| Firefox | passed | passed | passed |
| CSP violations | `0` | `0` | `0` |
| Requests outside the prefix | — | `0` | `0` |
| Live events | `wss://…/v1/events` | `wss://…/ezdl/v1/events` | `wss://…/ezdl/v1/events` |
| State-changing requests with `X-EZDL-CSRF` | `6` of `6` | `6` of `6` | `6` of `6` |
| Cookie | `__Host-ezdl_session` | `__Host-ezdl_session_keep` | `__Host-ezdl_session_strip` |
| Cookie attributes | `HttpOnly; Secure; SameSite=Strict; Path=/` | same | same |
| Service workers | `0` | `0` | `0` |
| Manifest and icons load with the right type and size | yes | yes | yes |
| Chromium: reasons against installation | none | none | none |
| `/ezdl` leads to `/ezdl/` | — | `307` from the daemon | `301` from the proxy |

What we learned:

* A manifest `id` is resolved against the origin, not against the page. With `"id": "./"`, two daemons below one host would be the same app. The manifest therefore has no `id`; the start URL is the identity, and `W-10` keeps it that way.
* A proxy that removes the prefix must redirect `/ezdl` to `/ezdl/` itself. The daemon sees only `/` and cannot know the difference.

### 9.2 Installation on Android: not tested

Chromium for desktop reports no reason against installation when certificate errors are ignored for the test. That says nothing about a phone. No test was made with Chrome on Android, neither with a self-signed certificate nor with a trusted one, so we do not claim that installation works there. People who want it should use a certificate that the phone trusts. Firefox for desktop has no installation from a manifest; there only loading and the CSP were checked.

### 9.3 Size of the Web UI

| | `M7.4a` | Limit |
| :--- | ---: | ---: |
| JS, gzip | `41,653 B` | `120,000 B` |
| CSS, gzip | `3,077 B` | `20,000 B` |
| All files | `142,960 B` | `400,000 B` |

The manifest and the icons take `4,815 B`. SHA-256 of `apps/web/dist` from `scripts/hash-dist.mjs`: `21dfa1502b23130099698150b01624a3dd7f25d9953be9ed5c39c825315320ea` on Windows 11 and, for two clean builds, on the Linux runner.

### 9.4 Image size

Measured by `container-ci` in run `51273263133`:

| | `M7.3` | `M7.4a` | Change |
| :--- | ---: | ---: | ---: |
| `arm64` | `47,594,823 B` | `47,594,951 B` | `+128 B` |
| `amd64` | `40,743,361 B` | `40,795,345 B` | `+51,984 B` |

The limits, `60,000,000 B` for each image and the `arm64` limit at the end of the phase, are judged at `M7.6` (§12.1). The `arm64` limit was `48,154,871 B` when this was measured; both were met. The code grew more than these numbers show, because the linker fills up existing `64 KiB` steps on `arm64` (§8.5).

---

## 10. Milestone 7.4b — hand-off and `ezdl mcp`

### 10.1 `ezdl mcp`

`dist` build of `ezdl` (`remote`, `tui`, `mcp`) on Windows 11, three runs of `40` starts, from the start of the process to the first complete answer (`server/discover`):

| | Median | 95th percentile | Slowest | Limit |
| :--- | ---: | ---: | ---: | ---: |
| First answer | `12.3`–`12.4 ms` | `14.4`–`32.3 ms` | `55.6 ms` | `200 ms` |
| Exit after the input closes | `3.0`–`3.2 ms` | `3.5`–`6.9 ms` | `8.6 ms` | `1,000 ms` |

An earlier run, made while the computer compiled, had a median of `15.3 ms` and one or two starts over the limit, the slowest `510 ms`. The automatic test takes the best of eight starts, so it finds a slow program, not a busy machine.

`mcp` adds no crate to `ezdl`, and `Cargo.lock` is unchanged. The recorded sessions for both protocol versions and the tool list are in `crates/dm-cli/tests/snapshots`; `EZDL_UPDATE_SNAPSHOTS=1` writes them again.

The block on redirects outside `--allow-host` is proven in two parts: `ezdl mcp` passes the list on with every `add_download` (`mcp.rs`), and the daemon contacts no other host (`m74_allowed_hosts.rs`). One test over both is not possible on one computer, because `ezdl mcp` never allows a private address.

### 10.2 Hand-off

`m74_handoff.rs` runs two real daemons. A TLS server between them records what the remote receives, and can lose an answer, redirect, or behave like an older release. The policy table has `68` rows; the last four come with `M7.5`. The default `ezdl-daemon` for Linux still has `371` crates, although it now contains the remote client.

Refused, because the remote could not do the same job: downloads with vault credentials, with `allowed_hosts`, and anything that is not a plain `http` or `https` file.

### 10.3 Sizes

| | Size | Limit |
| :--- | ---: | ---: |
| `ezdl` (`dist`, Windows x64) | `5,399,552 B` | `8,000,000 B` |
| `ezdl` (`dist`, Linux x64) | `7,176,624 B` | `8,000,000 B` |
| Default `ezdl-daemon` (`dist`, Linux x64) | `22,002,560 B` | `23,000,000 B` |

Measured by the CI run `51301895514`. The container images, from `container-ci` in the same run:

| | `M7.4a` | `M7.4b` | Change |
| :--- | ---: | ---: | ---: |
| `arm64` | `47,594,951 B` | `47,922,631 B` | `+327,680 B` |
| `amd64` | `40,795,345 B` | `41,195,729 B` | `+400,384 B` |

**One target is missed.** The exit line of `M7.4` allowed the `arm64` image to grow by `150 KB`; it grew by `327,680 B`, five steps of `64 KiB`. The image contains `ezdl-daemon` with the new hand-off code, and the thin `ezdl` with `remotes` and `handoff`. The limits that decide are met: `60,000,000 B` for each image, and `48,154,871 B` for `arm64` at the end of the phase, which leaves `232,240 B` for `M7.5`.

In both images `ezdl mcp --help` ends with exit `2` and `unrecognized subcommand 'mcp'`.

---

## 11. Milestone 7.5 — trust and distribution

### 11.1 `S7.10` — may unsigned builds enter the package repositories?

Read from the upstream documents on 2026-12-23. Nothing was submitted.

**Winget community repository.** The [repository policies](https://github.com/microsoft/winget-pkgs/blob/master/doc/Policies.md), the [authoring guide](https://github.com/microsoft/winget-pkgs/blob/master/doc/Authoring.md), the [validation guide](https://github.com/microsoft/winget-pkgs/blob/master/doc/Validation.md) and the [Windows Package Manager policies](https://learn.microsoft.com/windows/package-manager/package/windows-package-manager-policies) contain no rule that an `exe` installer must be signed. They also do not say that unsigned installers are accepted, so this is the absence of a rule, not a promise. What a submission must pass:

- the installer is scanned with several antivirus engines, and Microsoft Defender scans the installed files; a detection rejects it, also when it is a false positive that the vendor does not resolve;
- the addresses must not have a poor SmartScreen reputation;
- the address uses HTTPS and comes from the publisher; the hash matches; the installation needs no input;
- three manifest files; the single-file form is not allowed; a person accepts the contributor agreement.

An unsigned file cannot inherit reputation from a certificate, so the first two points are the real risk for these builds.

**Scoop.** [`Main`](https://github.com/ScoopInstaller/Main#main-criteria) accepts only non-graphical, well-known developer tools (for example 500 stars or 150 forks on GitHub), so EASY DOWNLOAD is not eligible. [`Extras`](https://github.com/ScoopInstaller/Extras) takes what does not fit there; its pull-request form asks for an issue first. Neither document mentions signatures. An own bucket needs nobody's approval.

**Homebrew.** The [rules for casks](https://docs.brew.sh/Acceptable-Casks) require apps to pass Gatekeeper without switching it off, so the unsigned macOS builds are **not eligible for the official cask repository**. An own tap is possible.

**AUR** has no review before publication. The generated package is `easy-download-bin`.

### 11.2 Package-manager files

`packaging/manifests` has no dependency. `validate.mjs` checks the Winget and Scoop files against the published schemas. `winget validate` accepted the generated Winget files on Windows 11 (`Manifest validation succeeded.`). In CI, `brew style`, `ruby -c`, `bash -n` and `makepkg --printsrcinfo` check the rest. `release.yml` attaches the files to its run; the job has `contents: read`, no secret and no step that sends anything. That workflow was not run in this milestone; its dry run belongs to `M7.6`.

### 11.3 Steps after a download

`dm-daemon/tests/m75` downloads files from a local server and shows that the checksum file is requested, the scanner runs, the archive is extracted, and the hook and the webhook fire; that the default settings send no other request; and that a failed signature, checksum or scan stops everything after it.

### 11.4 Sizes

Measured by the CI run `51338175024`.

| | `M7.4b` | `M7.5` | Limit |
| :--- | ---: | ---: | ---: |
| `ezdl` (`dist`, Linux x64) | `7,176,624 B` | `7,405,416 B` | `8,000,000 B` |
| Default `ezdl-daemon` (`dist`, Linux x64) | `22,002,560 B` | `22,445,184 B` | `23,000,000 B` |
| `arm64` image | `47,922,631 B` | `48,381,383 B` | `48,154,871 B` at the end of the phase; `60,000,000 B` hard |
| `amd64` image | `41,195,729 B` | `41,709,321 B` | `60,000,000 B` hard |

**The `arm64` image is `226,512 B` above the limit of the phase.** It grew by `458,752 B`, seven steps of `64 KiB`; the exit line of `M7.5` allowed `150 KB`. The code that is now used for the first time, the post-download steps, is part of this, next to the new routes, minisign, receipts, and the space checks. No limit was changed. **Ruling after `M7.5`:** the Architect raised the limit of the phase to `+1,500 KB`, `48,504,871 B`, because of the post-download steps (`design.md` §8).

### 11.5 Actions cache

| | Total | Entries |
| :--- | ---: | ---: |
| Before | `10,520,677,346 B` | 72 |
| After the first run with the smaller cache | `11,121,644,392 B` | 73 |

The total after the run still contains one old entry of `631 MB`, and GitHub removes entries only some time after the total passes 10 GB. What one generation needs is the better measure: about `8.5 GB` for the eleven Rust caches present after the run, `0.9 GB` for Rust on the Windows desktop job, whose entry had already been removed, and about `1.0 GB` for BuildKit and npm. That is about `10.3 GB`, so the change helps but **does not reach the limit of 10 GB**. `remote-ci` found its cache in this run.

The run took 24 minutes, against 27 for the last run with code changes. `lint-and-fmt` and the two extension tests, which now read the cache of the Ubuntu test matrix, took one to two minutes.

---

## 12. Milestone 7.6 — Phase 7 exit

CI figures come from commit `e04fcfb`: CI on demand with the benchmarks, run `51376268173`; release dry run, run `51376261919`. The one-hour fuzz run `51367158961` used commit `aedc5b2`, whose parsers are the same. After `e04fcfb` only documents and one test changed.

**Final commit `e4ea69b`:** CI run `51389214018`, `27/27` jobs green on the first attempt, including `Test Matrix (macos-15)`.

**Architect Phase 7 exit sign-off: 2026-12-23, 10/10. The change is archived** as `openspec/changes/archive/2026-12-23-phase-7-native-media-and-ux`. Rulings: the two corrected texts of the specification (the functions of `dm-platform` with `unsafe`, and the three crates of `ezdl` that were already locked) are approved; the limits in §12.6, the metered reaction time by construction and the missing test on Android are accepted; the size of the Actions cache is accepted as it is.

### 12.1 Every target of `design.md` §8

| Metric | Target | Result | Met | Source |
| :--- | :--- | :--- | :---: | :--- |
| Plan a 2 MiB playlist | `< 50 ms` | HLS, 20,000 segments: `15.11 ms`; DASH, 40,000 segments in two tracks: `44.24 ms` (first run: `12.19` / `37.55 ms`) | yes | `stream_plan_bench.rs`, median of 21 |
| Segment throughput against a plain download | `>= 90 %` | `92 %` (`413` / `450 MB/s`); first run `108 %` | yes | `m71_streams` `throughput_is_close_to_a_plain_download` |
| Assembly speed | `>= 150 MB/s` | `695 MB/s`; first run `432 MB/s` | yes | `stream_assembly_bench.rs` `two_hours`, `3,671,980,334 B` |
| Frames in the output | 100 % | `1,080` of `1,080` pictures (`S7.1`), `1,419` of `1,419` (`S7.2`); `0` corrupted in Chromium | yes | §2, §6, `web-e2e` |
| Audio/video offset at the end | `<= 40 ms` | each track ends within `40 ms` of its source | yes | asserted by `encrypted_stream_with_separate_audio_is_saved` |
| Faststart output | 100 % | `moov` before `mdat` in every saved stream | yes | §2, asserted in `m71_streams` |
| Extra memory, 2-hour stream | `<= 96 MB` | `89,567,232 B` | yes | as the assembly speed |
| Downloaded again after a crash | unfinished segments only | `0` finished segments, killed while downloading and while assembling | yes | `a_daemon_killed_while_downloading_fetches_only_the_missing_segments`, `a_daemon_killed_while_assembling_finishes_without_downloading_again` |
| Diagnostics response, p95 | `< 50 ms` | `0.87 ms` with 16 downloads (debug build) | yes | `sixteen_downloads_are_diagnosed_quickly_and_silently` |
| Cost of asking once a second | `< 1 %` | `-0.02 %`, which is noise | yes | `m73` `speed::polling` |
| Reaction to a metered network | `<= 35 s` | at most `15 s` between two questions, plus one answer | yes | by construction (`POLL`); pause and resume are tested with a shorter interval, the full time was not measured |
| `ezdl mcp` first response | `< 200 ms` | median `12.4 ms`, slowest `55.6 ms` | yes | §10.1, local; not measured again |
| Idle daemon memory | `< 25 MB` | `17,502,208 B` on Linux x64, empty database | yes | `perf-benchmarks` |
| `arm64` image | `<= 48,504,871 B` | `48,381,383 B` (`+1,376,512 B` in Phase 7) | yes | `container-ci` |
| `amd64` image | `<= 60,000,000 B` | `41,710,729 B` | yes | `container-ci` |
| Default `ezdl-daemon`, `dist` | `<= 23,000,000 B` | `22,446,720 B` | yes | `remote-ci` |
| `ezdl`, `dist` | `<= 8,000,000 B` | `7,405,416 B` | yes | `remote-ci` |

### 12.2 Installers against Phase 6

Phase 6 = run `51025122257` (`afffd6c`); Phase 7 = run `51376261919`. Bytes. Limits: below `20,000,000` and at most `+1,000,000`; AppImages contain GTK and WebKit and have their own limit of `120,000,000`.

| Installer | Phase 6 | Phase 7 | Change |
| :--- | ---: | ---: | ---: |
| windows-x86_64 `.exe` | `7,863,035` | **`8,463,804`** | `+600,769` |
| windows-x86_64 `.msi` | `11,075,584` | **`11,702,272`** | `+626,688` |
| windows-aarch64 `.exe` | `6,969,525` | **`7,537,560`** | `+568,035` |
| macos-x86_64 `.dmg` | `11,408,433` | **`12,086,857`** | `+678,424` |
| macos-aarch64 `.dmg` | `10,342,067` | **`10,973,040`** | `+630,973` |
| linux-x86_64 `.deb` | `13,502,072` | **`14,129,466`** | `+627,394` |
| linux-x86_64 `.rpm` | `13,506,179` | **`14,136,979`** | `+630,800` |
| linux-x86_64 `.AppImage` | `90,888,696` | **`91,470,328`** | `+581,632` |
| linux-aarch64 `.deb` | `12,895,728` | **`13,520,848`** | `+625,120` |
| linux-aarch64 `.rpm` | `12,900,115` | **`13,523,849`** | `+623,734` |
| linux-aarch64 `.AppImage` | `88,480,264` | **`89,033,224`** | `+552,960` |

**This target failed first and was fixed, not relaxed.** In the dry run `51367166588` the `.msi` had grown by `1,007,616 B`, the x64 `.deb` by `1,015,650 B` and the x64 `.rpm` by `1,021,108 B`. Most of the growth is the new code of the daemon. The avoidable part was in `ezdl-native-host` (`+249 KB` compressed): it was built together with the daemon, so it got crate features that it does not use, and it was optimised for speed. It is now built on its own and for size. `release.yml` compares every installer with Phase 6 and fails above the limit.

### 12.3 One hour of fuzzing for each new target

| Target | Executions | Peak memory | Findings |
| :--- | ---: | ---: | ---: |
| `fuzz_hls_segment_plan` | `21,782,222` | `296 MB` | 0 |
| `fuzz_mp4_fmp4_demux` | `13,263,550` | `407 MB` | 0 |
| `fuzz_curl_parser` | `30,321,952` | `579 MB` | 0 |

`fuzz_hls_segment_plan` and `fuzz_mp4_fmp4_demux` ran with `-rss_limit_mb=512`, `fuzz_curl_parser` with `2048`. All 20 targets compile in the CI job `fuzz-compile`; the other 17 were not run for an hour in this milestone.

### 12.4 End-to-end coverage by surface

| Surface | CI job | What runs |
| :--- | :--- | :--- |
| CLI | `test-matrix` on five systems | `local_cli.rs`, `mcp.rs`, `tui_tests.rs` start the real `ezdl` and `ezdl-daemon` |
| Daemon | `test-matrix`, `remote-ci` | `m71_streams`, `m72_sidecars`, `m73`, `m74_allowed_hosts`, `m74_handoff` (two daemons), `m75`: real daemon, local servers, killed and restarted |
| Desktop | `frontend-ci`, `desktop-rust` on five systems | components against a mocked bridge; the Rust side against a mock daemon. **No test drives the finished window.** |
| Extension | `extension-e2e-chromium`, `extension-e2e-firefox` | `m33`, `m34`, `m35`, `m45`, `m72` in Chromium with the real native host and daemon; Firefox native messaging. The Phase 7 stream picker is tested in Chromium only. |
| Web UI | `web-e2e` | Playwright in Chromium and Firefox at `/` and behind two kinds of proxy; streams saved without a sidecar and played in Chromium |
| Container | `container-ci` on `amd64` and `arm64` | hardened start, health, sidecars under a `noexec` `/tmp`, sizes, `SIGTERM` |

### 12.5 Found and fixed during the exit check

An independent check of all 80 requirements and 220 scenarios of the change led to these changes:

- A playlist whose segments point to an internal address written as a number is refused when it is inspected, not only when it is downloaded.
- A daemon without an approved FFmpeg tells `yt-dlp` not to look for one on `PATH`; an approved FFmpeg that was changed is an error.
- A helper program on a `noexec` volume fails with a message that names the cause.
- "Resume anyway" on a metered connection survives a short time in which the system gives no answer.
- The desktop app sends the two new settings only when they were changed, so an older daemon accepts the rest.
- The extension forgets the found streams when its permission is withdrawn.
- A deleted download leaves no settings row; two older kinds of row (`dl_motw`, `dl_proto`) used to stay behind.
- Planning a large DASH manifest read the whole XML three times (`105 ms` on the development computer). It now reads only the chosen parts again. The margin on the CI runner is small (`44 ms` of `50 ms`), and the development computer needs `68 ms`.
- Four texts of the specification were made to match the approved code: the `arm64` and crate limits, the two functions of `dm-platform` with `unsafe`, the diagnostics answer and the order of the extension badge.

### 12.6 Known limits

**Behaviour**

- The daemon can find `yt-dlp` or FFmpeg on `PATH` and suggest them, but no interface shows the suggestion yet.
- The Web UI was not installed on an Android phone (§9.2).
- An fMP4 file whose `esds` box leaves out the `SLConfigDescriptor` is refused (§5).
- The installers are not signed by Apple or Microsoft (§11.1). Without `MINISIGN_SECRET_KEY` the release has no minisign signature.
- The Actions cache of one generation is about as large as the limit of 10 GB (§11.5).

**Tests that are weaker than the wording of the specification**

- Streams: the caps of 2,000,000 samples and 256 MiB for a segment have no test at their real size; HEVC in a transport stream is tested on parts; a codec change is tested in the engine, not in a whole job; the mark of the web is checked on Windows only.
- Helper programs: the branches for symbolic links and file permissions, the offer to update a program below its minimum version, and a full disk while unpacking have no test.
- Hand-off: a remote that is down or refuses the key is tested only in part; `ezdl handoff` without `--send-headers` is not run against a daemon; there is no recorded client or daemon of an earlier release to test against.
- `ezdl mcp`: the time to the first answer is measured without a daemon, and the automatic test takes the best of eight starts; the output on standard error is not checked.
- Metered connections: that there is one message in the log, and that a download continues from its saved position, is not asserted.
- Diagnostics: the answer for a remote key with the `read` scope is checked by its status, not its content.
- The key of the operating system's credential store is tested on Windows; on macOS and Linux only the choice of the store is.
- The diagnosis "the server limits each connection" is measured while a transfer starts. If the computer stalls then, the answer stays "unknown"; this happened once on a macOS runner, and the test now tries up to three transfers.
- The desktop message for a download that went to the second folder has no test.
- The exact crate lists are compared for Linux x64 only.
