# workspace-and-ci Delta Specification

## MODIFIED Requirements

### Requirement: Size, Image and Web CI Gates
CI MUST enforce default `ezdl-daemon` `<= 23,000,000 B`, `remote+web-ui` daemon `<= 24,000,000 B`, `ezdl` `<= 8,000,000 B`, `ezdl-plugin-host` `<= 4,000,000 B` and OCI image `<= 60,000,000 B` uncompressed, and MUST run jobs `remote-ci`, `web-ci`, `web-e2e`, `container-ci` (native `linux/amd64` and `linux/arm64`) and `plugins-ci`.

#### Scenario: Oversize artifact fails CI
- **WHEN** any budgeted artifact exceeds its limit
- **THEN** the corresponding gate fails

#### Scenario: Fuzz targets compile
- **WHEN** `Fuzz Targets Build Check` runs after Phase 7
- **THEN** all 20 targets including `fuzz_remote_auth_header`, `fuzz_cookie_header`, `fuzz_plugin_manifest`, `fuzz_plugin_frame`, `fuzz_hls_segment_plan`, `fuzz_mp4_fmp4_demux` and `fuzz_curl_parser` compile

### Requirement: Desktop Installer Size Unchanged
Desktop installers MUST stay `< 20,000,000 B` (AppImage, which bundles its runtime libraries: `<= 120,000,000 B`), enforced by `release.yml`, and MUST NOT grow by more than `0.05 MB` against the previous phase's release dry run, except in Phase 7, where the native media engine is added and the limit is `1,000,000 B`.

#### Scenario: Release dry run compared
- **WHEN** the Phase 6 release dry run finishes
- **THEN** each installer size is compared with the Phase 5 dry run and recorded in the baseline document

#### Scenario: Phase 7 growth checked
- **WHEN** the Phase 7 release dry run finishes
- **THEN** each installer is compared with Phase 6 dry run `51025122257`, and growth above `1,000,000 B` fails the exit gate

## ADDED Requirements

### Requirement: Phase 7 Dependency Baseline
The default Linux daemon MUST contain exactly the reviewed list of `371` crates; `shiguredo_mp4` at exactly `2026.5.0` is the only addition. On macOS the daemon MAY also contain `block2`, `objc2` and `objc2-encode`. Phase 7 MUST add no other package to `Cargo.lock`. `ezdl` MAY use the already locked `blake3`, `arrayvec` and `constant_time_eq` for `ezdl receipt verify`. All banned-crate, single-`h3`, advisory and license checks MUST pass on all six targets without exceptions.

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
