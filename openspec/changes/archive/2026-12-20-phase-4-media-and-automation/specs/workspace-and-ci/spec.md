## ADDED Requirements

### Requirement: `dm-postproc` 11-Crate Boundary and Phase 4 Fuzz Targets
Adding `crates/dm-postproc` as the 11th acyclic workspace crate MUST keep `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` strictly free of archive, media, and keyring dependencies across all 6 Tier-1 targets, and MUST compile 3 new `cargo-fuzz` targets in CI.

#### Scenario: Thin-client and zero-`ring` checks enforce `dm-postproc` isolation
- **WHEN** CI runs `boundary-audit`, `native-host-boundary`, and `desktop-supply-chain` across all 6 Tier-1 targets
- **THEN** `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` contain ZERO matches for `dm-postproc`, `zip`, `sevenz-rust2`, `tar`, `flate2`, `bzip2`, `ruzstd`, `lzma-rust2`, `keyring-core`, `ring`, `reqwest`, `openssl`, `openssl-sys`, and `native-tls`.

#### Scenario: Phase 4 fuzz targets compile under `fuzz-compile`
- **WHEN** CI executes `cargo fuzz build`
- **THEN** `fuzz_archive_member_paths`, `fuzz_hls_dash_manifest`, and `fuzz_checksum_file` compile cleanly alongside Phase 1 and Phase 3 targets.
