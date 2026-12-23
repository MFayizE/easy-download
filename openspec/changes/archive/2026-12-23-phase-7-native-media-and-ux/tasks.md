# Tasks: Phase 7 — Native Media Engine & v1.1 Category-Killer Pack

> **Status:** All milestones, 7.1–7.6, are approved. The Architect signed off Phase 7 on 2026-12-23 (10/10), and the change is archived. Each milestone starts only after the Architect approves the previous one.
>
> **Standing checks for every milestone:** `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace --locked -j 1`; `cargo audit --deny warnings`; `cargo deny check`; desktop Rust and frontend suites; extension suite; `apps/web` suite including `check-web-security.mjs`; banned-crate and dependency checks on all 6 targets; `openspec validate --all --strict`; full CI green.
>
> **Rules for every task:** a task is done only when its stated check passes. Tests and documentation land with the code they cover. A spike result that changes a limit marked † in `design.md` is recorded in this file.

## 0. Gates

- [x] 0.1 Phase 6 archived (`4217767`); Phase 7 Gate 1 approved with rulings `OD-7.1`–`OD-7.6`. Verify: rulings recorded in `design.md` §10.
- [x] 0.2 Gate 2 documents: research, `design.md`, 19 specs, this file, and amendments to docs `03`, `06`, `07` and `09`. Verify: `openspec validate --all --strict` reports 31 passed, 0 failed, and the commit contains documents only.

## 1. Milestone 7.1 — Native Media Engine

- [x] 1.1 **Spike `S7.5` (first).** Change `docker/Dockerfile` to digest-pinned `base-nossl-debian13:nonroot`, and copy `libgcc_s.so.1` and `libz.so.1` with their package status and license files. Build natively on `amd64` and `arm64`. Verify: both images start, pass the health check and stop with exit `0`; the file list has no `libssl`, `libcrypto` or `libstdc++`; the inventory lists both copied packages; the sizes are recorded as the Phase 7 baseline. If the spike fails, stop and report before task 1.2.
- [x] 1.2 `S7.5` part 2 (`RF-4`): in the hardened container, run `yt-dlp --version` and `deno --version` with `/tmp` mounted `noexec`, with and without `TMPDIR` on the data volume. Verify: all four results and the recommended setting are in the container documentation, and a CI step repeats the recommended case.
- [x] 1.3 Add `shiguredo_mp4 = "=2026.5.0"` to `dm-protocols` only, and update the exact crate baseline to 371. Verify: the CI list check passes, and the crate is absent from `dm-core`, `dm-cli`, `dm-native-host` and `dm-plugins` on all 6 targets.
- [x] 1.4 HLS planner: master and media playlists, audio renditions, `EXT-X-MAP`, byte ranges, keys, discontinuities, all limits, live refusal. Verify: unit tests for every scenario of "Bounded Stream Planning"; property test that no input exceeds a limit.
- [x] 1.5 DASH planner on `roxmltree`: `SegmentTemplate`, `SegmentTimeline`, `SegmentList`, `SegmentBase`; refuse dynamic and multi-period manifests. **Spike `S7.3`** on real manifests. Verify: repeat-count overflow test and recorded `S7.3` results.
- [x] 1.6 DRM refusal in the planner and at the init section, independent of the existing classifier. Verify: one refusal test per DRM signal, including `encv` hidden behind an unencrypted playlist; no license or key request is made.
- [x] 1.7 Box splitter and sample-count guard. Verify: the 112-byte case is refused with less than 16 MiB of memory growth; limits across several `trun` boxes; `styp`, `sidx`, trailing boxes and multiple pairs accepted.
- [x] 1.8 `fuzz_hls_segment_plan` and `fuzz_mp4_fmp4_demux` with seed inputs and a 512 MiB memory limit (19 targets). Verify: both compile in CI, run in the nightly workflow, and complete a 10-minute local run without a finding. *Note:* the development host has no `cargo-fuzz`, so the 10-minute runs were made on a CI runner (run `51118635495`).
- [x] 1.9 TS and packed AAC input: packet sync, PAT/PMT, PES, frame reassembly with a fallback when delimiters are missing, ADTS, HEVC, 33-bit wrap, size limits. **Spikes `S7.1` and `S7.2`** on real streams. Verify: 1,080 of 1,080 frames on the reference layout; wrap, truncation and unknown-stream-type tests; recorded spike results.
- [x] 1.10 Clear-key AES-128: explicit and implied `IV`, rotation, 16-byte check, `Redacted` storage. Verify: known-answer tests; a scan of the database, journal, logs and staging folder for a marker key finds nothing.
- [x] 1.11 Segment fetcher on `dm-net`: parallel within existing limits, origin rules for credentials, per-segment durability, resume. Verify: SSRF, rebinding and redirect tests for playlist, key, init and segment URLs; no credentials across origins; throughput at least 90 % of a plain HTTP download on a local server †.
- [x] 1.12 Two-pass layout and assembly: exact `moov` size, download mark before the rename, `computed_blake3` stored in the `Verifying → Finalizing` transaction, staging cleanup. **Spike `S7.4`** for a 5-hour stream. Verify: faststart on every fixture; frame counts equal; end offset within 40 ms; crash tests during download and assembly; recorded memory use. *Note (for review):* the job enters `Finalizing` before assembly, so that progress shows under that state as the specifications require. The hash is therefore stored by a second transaction while the row is already `Finalizing`, still before the rename, and not in a `Verifying → Finalizing` step.
- [x] 1.13 `POST /v1/streams/inspect` and `POST /v1/streams` with policy rows `control`, including the remote rules (`RF-2`). Verify: route completeness and scope matrix; remote tests for private address, `proxy`, folder outside the root, link escape, reserved header, more than 32 headers, and insufficient space for twice the size. *Note:* insufficient space is proven through the local route, which runs the same check. A remote test cannot reach a local test server, because private addresses are refused for remote callers.
- [x] 1.14 `ezdl stream inspect|add` and the desktop "Finalizing" progress. Verify: end-to-end test from a local HLS server to a playable file, decoded in headless Chromium, with no sidecar installed.
- [x] 1.15 Update docs `04`, `06`, `07` and `08`, and add `docs/benchmarks/phase-7-native-media-baseline.md` with the first figures. Verify: assembly speed at least 150 MB/s and memory within 96 MB, or the difference is reported for a ruling.
- **Exit 7.1:** `T44`–`T46` tests green; `arm64` image growth ≤ 600 KB over task 1.1; default daemon ≤ 23,000,000 B; standing checks green.

  ```bash
  cargo test -p dm-protocols --locked && cargo test -p dm-daemon --locked -j 1
  cargo fuzz build --target x86_64-unknown-linux-gnu
  cargo deny check && cargo audit --deny warnings
  ```

## 2. Milestone 7.2 — `yt-dlp`, Deno and the Extension

- [x] 2.1 `SidecarKind::Deno` with managed install of `v2.9.9`: `.zip` with one expected file, size limit, standard and PowerShell checksum formats, GitHub digest comparison. Verify: tests for disagreeing hashes, additional file, link, `..`, duplicate name and oversized file; fixtures for both checksum formats.
- [x] 2.2 Approval of local Deno `>= 2.8.1` and Node `>= 22` through `approve_sidecar_path`; Node has no install route. Verify: accept and refuse tests at the version limits; a changed file needs new approval.
- [x] 2.3 Explicit runtime arguments and a check before each start. Verify: argument snapshot contains `--no-js-runtimes`, `--js-runtimes <name>:<absolute path>` and `--no-remote-components`; on Windows, a planted `deno.exe` in the working directory is never started.
- [x] 2.4 Private `yt-dlp` temporary folder if task 1.2 showed that it is needed. Verify: mode `0700`, removed after success, failure and cancellation.
- [x] 2.5 Update check, update, minimum versions and rollback, with `local-only` routes. Verify: interrupted update keeps the old version; versions below the minimum do not start; rollback below the minimum is refused.
- [x] 2.6 First-use prompt in the desktop app. Verify: component test that nothing is requested before acceptance; declining leaves native streams working.
- [x] 2.7 Native host RPC `enqueue_stream`, and `inspect_stream` moved to the native engine. Verify: closed-type tests, duplicate-key test, older-host test, and proof that no process starts.
- [x] 2.8 Extension badge count, `Alt+Shift+V` and the paired picker. Verify: unit tests for badge precedence; Chromium and Firefox end-to-end tests; `R-1`–`R-14` pass with unchanged permissions.
- [x] 2.9 **Spike `S7.9`:** one real YouTube download with managed Deno and one with Node. Verify: results recorded with versions and date. This is a manual check, not a CI job.
- **Exit 7.2:** `T47` tests green; `arm64` growth ≤ 80 KB; extension zips reproducible; standing checks green.

  ```bash
  cargo test -p dm-postproc -p dm-native-host --locked
  npm --prefix apps/extension run check && npm --prefix apps/extension test
  ```

## 3. Milestone 7.3 — Power-User Features

- [x] 3.1 `dm_protocol::curl::parse_curl_command` for POSIX, `$'…'` and Windows `cmd` quoting, with a closed option list (`RF-1`). Verify: paired fixtures copied from Chromium and Firefox; refusal tests for `-K`, `@file`, cookie files, bodies, `--output-dir`, `-u` and every unsafe `-o` form; a scan showing no secret in error text.
- [x] 3.2 `fuzz_curl_parser` (20 targets). Verify: compiles in CI; 10-minute run without a finding; the output name always passes the path rules.
- [x] 3.3 `ezdl add --curl -`. Verify: works from standard input; an argument value exits with code `2`.
- [x] 3.4 Add dialog: curl import with review, header editor with masking, and five recent folders from `GET /v1/folders/recent`. Verify: component and accessibility tests; remote callers see only folders inside the root.
- [x] 3.5 `GET /v1/downloads/{id}/diagnostics`, `ezdl why` and the details panel. Verify: a simulated server for each cause; an unclear case returns unknown; p95 below 50 ms with 16 downloads; no additional requests reach the server.
- [x] 3.6 `dm-platform` feature `metered`: Windows COM interface, Linux `zbus`, macOS `block2 0.6.2`. **Spikes `S7.6` and `S7.7`.** Verify: live call on each CI system; error, timeout and unknown cases; `objc2-exception-helper` absent; `unsafe` only in `dm-platform`, each block with a safety comment.
- [x] 3.7 Boundary checks: `zbus`, `block2` and the feature are absent from `ezdl`, the native host and the plugin host. Verify: a deliberate violation fails the check.
- [x] 3.8 Automatic pause and resume, stored reason, one-time suggestion. Verify: tests for manual pause, manual resume, restart while metered, and an active kill switch.
- **Exit 7.3:** `T48` tests green; `arm64` growth ≤ 170 KB; Linux baseline still 371; standing checks green.

  ```bash
  cargo test -p dm-protocol -p dm-platform --locked && cargo test -p dm-daemon --locked -j 1
  npm --prefix apps/desktop test
  ```

## 4. Milestone 7.4 — Remote and AI

Delivered in two parts: `M7.4a` is `4.1`, `4.2`, `4.3` and `4.5`; `M7.4b` is `4.4`, `4.6` and `4.7`. The three release benchmarks run on demand (`perf-benchmarks`) and are required at `M7.6`, as is the limit for the image size of the whole phase.

- [x] 4.1 `--base-path`: validation, one prefix removal before routing, redirect to the final slash, and base paths in `ezdl --remote`. Verify: the full policy matrix gives the same results with and without a prefix; path-confusion tests; invalid values refused at startup.
- [x] 4.2 Cookie instance suffix. Verify: two daemons on one host; attributes unchanged under a base path; invalid suffix refused.
- [x] 4.3 Web UI: relative URLs, web manifest and icons, `manifest-src 'self'` in the daemon and `W-8`, sign-in attributes, and a check that forbids service workers. **Spike `S7.8`.** Verify: Playwright at `/`, behind a proxy that keeps the prefix and behind one that removes it; no CSP violation; size limits still met.
- [x] 4.4 Saved remotes and hand-off (`RF-3`), with `local-only` routes and the key in the OS credential store. Verify: `http` refused for private addresses too; wrong pin fails before the key is sent; headers sent only with `send_headers: true`; lost response creates one job; the private-network exception does not reach downloads.
- [x] 4.5 Optional `allowed_hosts` on enqueue. Verify: a redirect to another host is refused before contact.
- [x] 4.6 `ezdl mcp` for `2025-11-25` and `2026-07-28`, as a `dm-cli` feature. Verify: recorded sessions for both versions; tool-list snapshot; write tools refused without `--allow-write`; query strings removed; rate limit; host list; exit when input closes.
- [x] 4.7 Keep `mcp` out of the image. Verify: the container job shows that the command does not exist.
- **Exit 7.4:** `T49` and `T50` tests green; all 68 policy rows covered (the last 4 of the 72 come with the receipt and signing-key routes in `M7.5`); `arm64` growth ≤ 150 KB (missed: `+327,680 B`; the image is still `232,240 B` below the limit of the phase, see §10.3 of the baseline); `ezdl` ≤ 8,000,000 B; standing checks green.

  ```bash
  cargo test -p dm-ipc --features remote,web-ui --locked && cargo test -p dm-cli --locked
  npm --prefix apps/web test && npm --prefix apps/web run security
  ```

## 5. Milestone 7.5 — Trust and Distribution

- [x] 5.1 minisign verification with the locked `aws-lc-rs` and `blake2`; approved keys through `local-only` routes. Verify: upstream-tool fixtures; wrong key, unknown key, changed trusted comment and old format; a failed check prevents extraction and actions; no new crate.
- [x] 5.2 Signed receipts, `ezdl receipt export|verify`, and careful wording in the UI. Verify: each changed field is detected; no user information or query in the output; an existing file is not overwritten.
- [x] 5.3 Free-space check before extraction. Verify: too large, understated, overflowing and undeclared sizes.
- [x] 5.4 `overflow_dir`. Verify: each scenario of "Overflow Folder"; remote callers stay inside the root.
- [x] 5.5 Winget, Scoop, Homebrew-tap and AUR generators in `release.yml`. **Spike `S7.10`.** Verify: hashes match `SHA256SUMS`; validators pass; hostile version text refused; no publishing credentials in the workflow.
- **Exit 7.5:** `T51` tests green; `arm64` growth ≤ 150 KB (missed: `+458,752 B`; the image is `226,512 B` above the limit of the phase and see §11.4 of the baseline; the Architect then raised the limit of the phase to `48,504,871 B`); standing checks green.

  ```bash
  cargo test -p dm-postproc -p dm-core --locked && cargo test -p dm-daemon --locked -j 1
  ```

## 6. Milestone 7.6 — Exit

- [x] 6.1 End-to-end suite across the CLI, desktop, extension, Web UI and container. Verify: green in CI.
- [x] 6.2 Security exit suite that maps each of `T44`–`T51` to passing tests. Verify: the table in doc `07` names every test.
- [x] 6.3 All 20 fuzz targets, one hour each for the three new ones. Verify: no open finding.
- [x] 6.4 Six-target `release.yml` dry run. Verify: every installer below 20,000,000 B and at most 1,000,000 B above Phase 6 run `51025122257`; both images at most 60,000,000 B; total `arm64` growth at most 1,500,000 B (`48,504,871 B`; the Architect raised it from 1,150,000 B after `M7.5`, because the six post-download steps of Phase 4 are now part of the daemon).
- [x] 6.5 Complete the baseline document with measured values. Verify: every target in `design.md` §8 has a result.
- [x] 6.6 Run `openspec-verify-change`. Verify: no critical issue.
- **Exit 7.6:** the Architect signs off Phase 7.

  ```bash
  openspec validate --all --strict
  gh workflow run release.yml
  ```

## Workflow follow-up

- Archive the change after the Phase 7 exit sign-off.
- Do not tag a release without the Architect's instruction.
