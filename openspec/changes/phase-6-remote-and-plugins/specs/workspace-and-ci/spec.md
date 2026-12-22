# workspace-and-ci Delta Specification

## ADDED Requirements

### Requirement: Acyclic 13-Crate Workspace and Feature-Gated Boundaries
The 13th crate `crates/dm-plugins` MUST depend, without features, only on `wasmi`, `serde`, `serde_json`, `sha2` and `base64`, and with the `supervisor` feature additionally only on `dm-net`, `dm-platform`, `aws-lc-rs`, `tokio`, `tokio-util` and `url`, and the `remote`, `web-ui`, `plugins`, `tui` features MUST be default-off in `ezdl-daemon` and `dm-cli` as specified, leaving default-build dependency trees unchanged.

#### Scenario: Default trees unchanged
- **WHEN** CI compares `cargo tree` of default `dm-daemon`, `dm-cli`, `dm-core`, `dm-native-host` and `ezdl-desktop` with the Phase 5 baseline
- **THEN** no remote, web, plugin or TUI crate has been added

### Requirement: Banned-Crate Gates With and Without Phase 6 Features
All 6 Tier-1 targets MUST have zero `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`, `zstd-sys` and `liblzma-sys` and a single `h3 v0.0.9`, with and without `--features remote`, `plugins` and `tui`, including `rcgen` pinned to `default-features = false, features = ["aws_lc_rs", "pem"]`.

#### Scenario: rcgen default features rejected
- **WHEN** a change enables `rcgen` default features
- **THEN** the `ring` ban fails CI

#### Scenario: Feature builds scanned
- **WHEN** the boundary job runs with `--features remote`
- **THEN** zero banned crates appear on all 6 targets

### Requirement: Size, Image and Web CI Gates
CI MUST enforce default `ezdl-daemon` `<= 23,000,000 B`, `remote+web-ui` daemon `<= 24,000,000 B`, `ezdl` `<= 8,000,000 B`, `ezdl-plugin-host` `<= 4,000,000 B`, OCI image `<= 100 MB`, Desktop installers `< 20,000,000 B` unchanged within `0.05 MB`, and jobs `remote-ci`, `web-ci`, `web-e2e`, `docker-smoke` (amd64 and arm64) and `plugin-ci`.

#### Scenario: Oversize artifact fails CI
- **WHEN** any budgeted artifact exceeds its limit
- **THEN** the corresponding gate fails

#### Scenario: Fuzz targets compile
- **WHEN** `Fuzz Targets Build Check` runs after Phase 6
- **THEN** all 17 targets including `fuzz_remote_auth_header`, `fuzz_cookie_header`, `fuzz_plugin_manifest` and `fuzz_plugin_frame` compile
