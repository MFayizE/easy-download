# workspace-and-ci Specification

## Purpose

Enforce the acyclic 9-crate Rust workspace architecture, permissive `MIT OR Apache-2.0` licensing, MSRV `1.95` compatibility, banned-crate hygiene (`ring`, `reqwest`), and Tier-1 cross-platform CI gates for `Downdeck`.

## Requirements

### Requirement: Acyclic 9-Crate Workspace and Dependency Boundaries
The workspace SHALL be organized into 9 crates (`dm-protocol`, `dm-platform`, `dm-core`, `dm-net`, `dm-storage`, `dm-db`, `dm-ipc`, `dm-daemon`, `dm-cli`) with `edition = "2024"` and `rust-version = "1.95"`, enforcing strict layer isolation so `dm-core` remains pure/I/O-free and `dm-cli` remains a thin IPC client.

#### Scenario: Pure domain core boundary holds
- **WHEN** `cargo tree -p dm-core` is inspected
- **THEN** `dm-core` MUST NOT depend on `hyper`, `quinn`, `rusqlite`, `axum`, `windows-sys`, or direct OS I/O crates

#### Scenario: Thin CLI client boundary holds
- **WHEN** `cargo tree -p dm-cli` is inspected
- **THEN** `dm-cli` MUST NOT depend on `rusqlite`, `axum`, `quinn`, `dm-core`, or `dm-db`

#### Scenario: Banned cryptography and HTTP crates are absent on all Tier-1 targets
- **WHEN** `cargo deny check` (`[graph].targets`), `cargo tree --target <tier1> -i ring` across all 6 Tier-1 targets (`x86_64`/`aarch64` Windows, Linux, macOS), and `cargo tree -i reqwest` are executed
- **THEN** zero instances of `ring` MUST be compiled or linked on any Tier-1 target (noting upstream `quinn-proto 0.11.19` adds an inactive `wasm32-unknown-unknown`-only metadata entry in `Cargo.lock`), and zero instances of `reqwest` MUST exist anywhere in `Cargo.lock`

### Requirement: Permissive License and Supply-Chain Enforcement
The workspace MUST declare `MIT OR Apache-2.0` licensing and include a `deny.toml` policy verified in CI via `cargo-deny` and `cargo-audit`, banning copyleft crates and known RustSec advisories (`RUSTSEC-2026-0459`, `RUSTSEC-2026-0346`, `RUSTSEC-2026-0349`) while allowlisting only the approved `fast-socks5` duplicates (`socket2 0.5.10`, `thiserror 1.0.69`).

#### Scenario: Supply-chain CI gates pass cleanly
- **WHEN** `cargo deny check` and `cargo audit --deny warnings` run on the workspace
- **THEN** both commands SHALL exit with status `0` with zero unapproved license violations, advisories, or banned crates

### Requirement: Tier-1 Cross-Platform PR CI Matrix
The repository SHALL define `.github/workflows/ci.yml` with read-only permissions (`contents: read`), SHA-pinned third-party actions, MSRV `1.95` verification, latest stable Tier-1 OS/arch matrix (`ubuntu-latest`, `ubuntu-24.04-arm`, `macos-15`, `macos-15-intel`, `windows-latest`, `windows-11-arm` with `clang-cl`), `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and prebuilt `cargo-fuzz` target compilation checks (`taiki-e/install-action`).

#### Scenario: PR CI workflow avoids retired runners and untrusted publish permissions
- **WHEN** `.github/workflows/ci.yml` is audited
- **THEN** it MUST NOT reference retired `macos-13`, MUST NOT grant `contents: write` or `id-token: write`, and MUST include `macos-15-intel` and `windows-11-arm` (`clang-cl`)

#### Scenario: Merge needs green jobs
- **WHEN** a pull request to `main` has a failed or unfinished job of `ci.yml`
- **THEN** GitHub does not offer the merge, because each job is a required check of the rule "Protect main". A new or renamed job is added to that rule

### Requirement: Reliable CI Results
A red run MUST mean that something is wrong with the change. `.github/workflows/rerun-without-runner.yml` SHALL start jobs again that GitHub cancelled because no runner was free, at most seven times for one run. It MUST NOT use code or files of the run, and MUST NOT start a run again in which any job failed for another reason. A test of a time limit MUST take the best of several measurements when one stall of the test machine could exceed the limit.

#### Scenario: No runner
- **WHEN** the only jobs without success carry the message that no runner acquired them
- **THEN** these jobs start again without a person

#### Scenario: Failed test beside a missing runner
- **WHEN** one job got no runner and a test failed in another
- **THEN** nothing starts again, and the run stays red

### Requirement: Empirical Phase 1 SLO Benchmark Verification
Phase 1 exit verification SHALL run a reproducible benchmark harness (`benches/`) verifying core SLO targets empirically with zero invented numbers: `BENCH-01` throughput `>= 125 MB/s` (`1 Gbps+`) with write buffer `<= 16 MiB`, `BENCH-04` `10 GiB` finalization latency `< 50 ms`, `BENCH-06` `50,000`-row FTS5 search `< 50 ms` p95, and `BENCH-07` `downdeck-daemon` idle RSS `< 25 MB`.

#### Scenario: Reproducible benchmark suite confirms all Phase 1 SLOs
- **WHEN** the `benches/` suite executes `BENCH-01`, `BENCH-04`, `BENCH-06`, and `BENCH-07` against local fixtures
- **THEN** empirical measurements MUST satisfy `>= 125 MB/s` (`<= 16 MiB` buffer), `< 50 ms` `10 GiB` finalization, `< 50 ms` p95 FTS5 search at 50k rows, and `< 25 MB` daemon idle RSS

### Requirement: `dm-postproc` 11-Crate Boundary and Phase 4 Fuzz Targets
Adding `crates/dm-postproc` as the 11th acyclic workspace crate MUST keep `dm-core`, `dm-cli`, `dm-native-host`, and `downdeck-desktop` strictly free of archive, media, and keyring dependencies across all 6 Tier-1 targets, and MUST compile 3 new `cargo-fuzz` targets in CI.

#### Scenario: Thin-client and zero-`ring` checks enforce `dm-postproc` isolation
- **WHEN** CI runs `boundary-audit`, `native-host-boundary`, and `desktop-supply-chain` across all 6 Tier-1 targets
- **THEN** `dm-core`, `dm-cli`, `dm-native-host`, and `downdeck-desktop` contain ZERO matches for `dm-postproc`, `zip`, `sevenz-rust2`, `tar`, `flate2`, `bzip2`, `ruzstd`, `lzma-rust2`, `keyring-core`, `ring`, `reqwest`, `openssl`, `openssl-sys`, and `native-tls`.

#### Scenario: Phase 4 fuzz targets compile under `fuzz-compile`
- **WHEN** CI executes `cargo fuzz build`
- **THEN** `fuzz_archive_member_paths`, `fuzz_hls_dash_manifest`, and `fuzz_checksum_file` compile cleanly alongside Phase 1 and Phase 3 targets.

### Requirement: Acyclic 12-Crate Workspace, Phase 5 Boundary Audits, and 13 Fuzz Targets
The 12th crate `crates/dm-protocols` MUST keep `dm-core`, `dm-cli`, `dm-native-host`, and `downdeck-desktop` free of Phase 5 protocol crates on all 6 Tier-1 targets, keep zero banned crates (`ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`), compile 13 fuzz targets, and keep all 6 native installers `< 20 MB`.

#### Scenario: Forbidden crate leak fails CI boundary audit
- **WHEN** any PR introduces `reqwest`, `ring`, `ssh2`, `axum-extra`, or `dm-protocols` into forbidden crates or any of the 6 Tier-1 targets
- **THEN** `Architecture & Zero-ring Boundary Audit`, `Native Host Boundary`, or `Desktop Supply-Chain & Boundary Audit` fails immediately

#### Scenario: New Phase 5 fuzz targets compile cleanly in CI
- **WHEN** `Fuzz Targets Build Check` runs on CI
- **THEN** all 13 `cargo-fuzz` targets including `fuzz_metalink_xml` and `fuzz_torrent_bencode` compile with zero errors

### Requirement: Acyclic 13-Crate Workspace and Feature-Gated Boundaries
The 13th crate `crates/dm-plugins` MUST depend, without features, only on `wasmi`, `serde`, `serde_json`, `sha2` and `base64`, and with the `supervisor` feature additionally only on `dm-net`, `dm-platform`, `aws-lc-rs`, `tokio`, `tokio-util` and `url`, The `remote`, `web-ui` and `plugins` features MUST be default-off in `downdeck-daemon`, leaving its default dependency tree unchanged; `dm-cli` ships `remote` and `tui` on by default.

#### Scenario: Default trees unchanged
- **WHEN** CI checks `dm-daemon` and `dm-cli` against their recorded dependency baselines, and `dm-core`, `dm-native-host` and `downdeck-desktop` against forbidden-crate lists
- **THEN** no remote, web, plugin or TUI crate has appeared outside the crate and feature that own it

### Requirement: Banned-Crate Gates With and Without Phase 6 Features
All 6 Tier-1 targets MUST have zero `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`, `zstd-sys` and `liblzma-sys` and a single `h3 v0.0.9`, with and without `--features remote`, `plugins` and `tui`, including `rcgen` pinned to `default-features = false, features = ["aws_lc_rs", "pem"]`.

#### Scenario: rcgen default features rejected
- **WHEN** a change enables `rcgen` default features
- **THEN** the `ring` ban fails CI

#### Scenario: Feature builds scanned
- **WHEN** the boundary job runs with `--features remote`
- **THEN** zero banned crates appear on all 6 targets

### Requirement: Size, Image and Web CI Gates
CI MUST enforce default `downdeck-daemon` `<= 23,000,000 B`, `remote+web-ui` daemon `<= 24,000,000 B`, `downdeck` `<= 8,000,000 B`, `downdeck-plugin-host` `<= 4,000,000 B` and OCI image `<= 60,000,000 B` uncompressed, and MUST run jobs `remote-ci`, `web-ci`, `web-e2e`, `container-ci` (native `linux/amd64` and `linux/arm64`) and `plugins-ci`.

#### Scenario: Oversize artifact fails CI
- **WHEN** any budgeted artifact exceeds its limit
- **THEN** the corresponding gate fails

#### Scenario: Fuzz targets compile
- **WHEN** `Fuzz Targets Build Check` runs after Phase 7
- **THEN** all 20 targets including `fuzz_remote_auth_header`, `fuzz_cookie_header`, `fuzz_plugin_manifest`, `fuzz_plugin_frame`, `fuzz_hls_segment_plan`, `fuzz_mp4_fmp4_demux` and `fuzz_curl_parser` compile

### Requirement: Desktop Installer Size Unchanged
Desktop installers MUST stay `< 20,000,000 B` (AppImage, which bundles its runtime libraries: `< 120,000,000 B`), enforced by `release.yml`, and MUST NOT grow by more than `0.05 MB` against the previous phase's release dry run, except in Phase 7, where the native media engine is added and the limit is `1,000,000 B`, in Phase 8, where the font and brand assets are added and the limit is `320,000 B`, and in version `0.1.0`, where the redesign, the helpers and the carried browser extension are added and the limit is `850,000 B` over Phase 7.

#### Scenario: Release dry run compared
- **WHEN** the Phase 6 release dry run finishes
- **THEN** each installer size is compared with the Phase 5 dry run and recorded in the baseline document

#### Scenario: Phase 7 growth checked
- **WHEN** the Phase 7 release dry run finishes
- **THEN** each installer is compared with Phase 6 dry run `51025122257`, and growth above `1,000,000 B` fails the exit gate

#### Scenario: Phase 8 growth checked
- **WHEN** a Phase 8 release dry run finishes
- **THEN** each installer is compared with the Phase 7 sizes in `.github/ci/phase-7-installer-sizes.txt`, and growth above `320,000 B` fails the run

#### Scenario: Growth of version 0.1.0 checked
- **WHEN** `release.yml` runs for version `0.1.0`
- **THEN** each installer is compared with the Phase 7 sizes in `.github/ci/phase-7-installer-sizes.txt`, and growth above `850,000 B` fails the run

#### Scenario: Missing baseline entry
- **WHEN** an installer has no entry in the size list
- **THEN** the run fails instead of skipping the comparison

### Requirement: Phase 7 Dependency Baseline
The default Linux daemon MUST contain exactly the reviewed list of `371` crates; `shiguredo_mp4` at exactly `2026.5.0` is the only addition. On macOS the daemon MAY also contain `block2`, `objc2` and `objc2-encode`. Phase 7 MUST add no other package to `Cargo.lock`. `downdeck` MAY use the already locked `blake3`, `arrayvec` and `constant_time_eq` for `downdeck receipt verify`. All banned-crate, single-`h3`, advisory and license checks MUST pass on all six targets without exceptions.

#### Scenario: Unreviewed crate
- **WHEN** a change adds a crate outside this list
- **THEN** the dependency check fails and names it

#### Scenario: macOS-only crates stay there
- **WHEN** CI inspects Linux and Windows trees
- **THEN** `block2`, `objc2` and `objc2-encode` are absent

#### Scenario: Media crate boundary
- **WHEN** CI inspects `dm-core`, `dm-cli`, `dm-native-host` and `dm-plugins`
- **THEN** `shiguredo_mp4` is absent from all of them

### Requirement: Phase 7 Unsafe Code Boundary
New `unsafe` code MUST be limited to `dm-platform`: the metered-network code, the creation of a private folder on Windows, and the question whether a folder accepts files on Unix. The stream engine, `curl` parser, MCP server, signature and receipt code MUST contain none.

#### Scenario: Unsafe outside the boundary
- **WHEN** `unsafe` is added to the stream engine, parser or MCP module
- **THEN** compilation or a CI check fails

### Requirement: Memory-Limited Media Fuzzing
The media fuzz targets MUST run with a memory limit of `512 MiB` and MUST include the `112`-byte sample-count case, transport stream input and real-world box layouts in their starting inputs.

#### Scenario: Guard removed
- **WHEN** the sample-count guard is disabled
- **THEN** the regression test for the `112`-byte case fails

### Requirement: Phase 8 Dependency Freeze
Phase 8 MUST NOT add, remove or update a Rust crate. The root and `fuzz` lock files MUST stay unchanged, and the desktop lock file MUST differ only in the name of the desktop package.

#### Scenario: Crate added
- **WHEN** a Phase 8 change adds a crate to the daemon
- **THEN** the comparison with the list of `371` crates fails and names it
