# workspace-and-ci Delta Specification

## ADDED Requirements

### Requirement: Acyclic 12-Crate Workspace, Phase 5 Boundary Audits, and 13 Fuzz Targets
The 12th crate `crates/dm-protocols` MUST keep `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` free of Phase 5 protocol crates on all 6 Tier-1 targets, keep zero banned crates (`ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`), compile 13 fuzz targets, and keep all 6 native installers `< 20 MB`.

#### Scenario: Forbidden crate leak fails CI boundary audit
- **WHEN** any PR introduces `reqwest`, `ring`, `ssh2`, `axum-extra`, or `dm-protocols` into forbidden crates or any of the 6 Tier-1 targets
- **THEN** `Architecture & Zero-ring Boundary Audit`, `Native Host Boundary`, or `Desktop Supply-Chain & Boundary Audit` fails immediately

#### Scenario: New Phase 5 fuzz targets compile cleanly in CI
- **WHEN** `Fuzz Targets Build Check` runs on CI
- **THEN** all 13 `cargo-fuzz` targets including `fuzz_metalink_xml` and `fuzz_torrent_bencode` compile with zero errors
