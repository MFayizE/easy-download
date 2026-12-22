# workspace-and-ci Specification

## Purpose

Enforce the acyclic 9-crate Rust workspace architecture, permissive `MIT OR Apache-2.0` licensing, MSRV `1.95` compatibility, banned-crate hygiene (`ring`, `reqwest`), and Tier-1 cross-platform CI gates for `EASY DOWNLOAD`.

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

### Requirement: Empirical Phase 1 SLO Benchmark Verification
Phase 1 exit verification SHALL run a reproducible benchmark harness (`benches/`) verifying core SLO targets empirically with zero invented numbers: `BENCH-01` throughput `>= 125 MB/s` (`1 Gbps+`) with write buffer `<= 16 MiB`, `BENCH-04` `10 GiB` finalization latency `< 50 ms`, `BENCH-06` `50,000`-row FTS5 search `< 50 ms` p95, and `BENCH-07` `ezdl-daemon` idle RSS `< 25 MB`.

#### Scenario: Reproducible benchmark suite confirms all Phase 1 SLOs
- **WHEN** the `benches/` suite executes `BENCH-01`, `BENCH-04`, `BENCH-06`, and `BENCH-07` against local fixtures
- **THEN** empirical measurements MUST satisfy `>= 125 MB/s` (`<= 16 MiB` buffer), `< 50 ms` `10 GiB` finalization, `< 50 ms` p95 FTS5 search at 50k rows, and `< 25 MB` daemon idle RSS

### Requirement: `dm-postproc` 11-Crate Boundary and Phase 4 Fuzz Targets
Adding `crates/dm-postproc` as the 11th acyclic workspace crate MUST keep `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` strictly free of archive, media, and keyring dependencies across all 6 Tier-1 targets, and MUST compile 3 new `cargo-fuzz` targets in CI.

#### Scenario: Thin-client and zero-`ring` checks enforce `dm-postproc` isolation
- **WHEN** CI runs `boundary-audit`, `native-host-boundary`, and `desktop-supply-chain` across all 6 Tier-1 targets
- **THEN** `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` contain ZERO matches for `dm-postproc`, `zip`, `sevenz-rust2`, `tar`, `flate2`, `bzip2`, `ruzstd`, `lzma-rust2`, `keyring-core`, `ring`, `reqwest`, `openssl`, `openssl-sys`, and `native-tls`.

#### Scenario: Phase 4 fuzz targets compile under `fuzz-compile`
- **WHEN** CI executes `cargo fuzz build`
- **THEN** `fuzz_archive_member_paths`, `fuzz_hls_dash_manifest`, and `fuzz_checksum_file` compile cleanly alongside Phase 1 and Phase 3 targets.

### Requirement: Acyclic 12-Crate Workspace, Phase 5 Boundary Audits, and 13 Fuzz Targets
The 12th crate `crates/dm-protocols` MUST keep `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` free of Phase 5 protocol crates on all 6 Tier-1 targets, keep zero banned crates (`ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`), compile 13 fuzz targets, and keep all 6 native installers `< 20 MB`.

#### Scenario: Forbidden crate leak fails CI boundary audit
- **WHEN** any PR introduces `reqwest`, `ring`, `ssh2`, `axum-extra`, or `dm-protocols` into forbidden crates or any of the 6 Tier-1 targets
- **THEN** `Architecture & Zero-ring Boundary Audit`, `Native Host Boundary`, or `Desktop Supply-Chain & Boundary Audit` fails immediately

#### Scenario: New Phase 5 fuzz targets compile cleanly in CI
- **WHEN** `Fuzz Targets Build Check` runs on CI
- **THEN** all 13 `cargo-fuzz` targets including `fuzz_metalink_xml` and `fuzz_torrent_bencode` compile with zero errors

### Requirement: Acyclic 13-Crate Workspace and Feature-Gated Boundaries
The 13th crate `crates/dm-plugins` MUST depend, without features, only on `wasmi`, `serde`, `serde_json`, `sha2` and `base64`, and with the `supervisor` feature additionally only on `dm-net`, `dm-platform`, `aws-lc-rs`, `tokio`, `tokio-util` and `url`, The `remote`, `web-ui` and `plugins` features MUST be default-off in `ezdl-daemon`, leaving its default dependency tree unchanged; `dm-cli` ships `remote` and `tui` on by default.

#### Scenario: Default trees unchanged
- **WHEN** CI checks `dm-daemon` and `dm-cli` against their recorded dependency baselines, and `dm-core`, `dm-native-host` and `ezdl-desktop` against forbidden-crate lists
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
CI MUST enforce default `ezdl-daemon` `<= 23,000,000 B`, `remote+web-ui` daemon `<= 24,000,000 B`, `ezdl` `<= 8,000,000 B`, `ezdl-plugin-host` `<= 4,000,000 B` and OCI image `<= 100 MB`, and MUST run jobs `remote-ci`, `web-ci`, `web-e2e`, `container-ci` (native `linux/amd64` and `linux/arm64`) and `plugins-ci`.

#### Scenario: Oversize artifact fails CI
- **WHEN** any budgeted artifact exceeds its limit
- **THEN** the corresponding gate fails

#### Scenario: Fuzz targets compile
- **WHEN** `Fuzz Targets Build Check` runs after Phase 6
- **THEN** all 17 targets including `fuzz_remote_auth_header`, `fuzz_cookie_header`, `fuzz_plugin_manifest` and `fuzz_plugin_frame` compile

### Requirement: Desktop Installer Size Unchanged
Desktop installers MUST stay `< 20,000,000 B` (AppImage, which bundles its runtime libraries: `<= 120,000,000 B`), enforced by `release.yml`, and MUST NOT grow by more than `0.05 MB` against the previous phase's release dry run.

#### Scenario: Release dry run compared
- **WHEN** the Phase 6 release dry run finishes
- **THEN** each installer size is compared with the Phase 5 dry run and recorded in the baseline document
