# workspace-and-ci Delta Specification

## MODIFIED Requirements

### Requirement: Desktop Installer Size Unchanged
Desktop installers MUST stay `< 20,000,000 B` (AppImage, which bundles its runtime libraries: `< 120,000,000 B`), enforced by `release.yml`, and MUST NOT grow by more than `0.05 MB` against the previous phase's release dry run, except in Phase 7, where the native media engine is added and the limit is `1,000,000 B`, and in Phase 8, where the font and brand assets are added and the limit is `320,000 B`.

#### Scenario: Release dry run compared
- **WHEN** the Phase 6 release dry run finishes
- **THEN** each installer size is compared with the Phase 5 dry run and recorded in the baseline document

#### Scenario: Phase 7 growth checked
- **WHEN** the Phase 7 release dry run finishes
- **THEN** each installer is compared with Phase 6 dry run `51025122257`, and growth above `1,000,000 B` fails the exit gate

#### Scenario: Phase 8 growth checked
- **WHEN** a Phase 8 release dry run finishes
- **THEN** each installer is compared with the Phase 7 sizes in `.github/ci/phase-7-installer-sizes.txt`, and growth above `320,000 B` fails the run

#### Scenario: Missing baseline entry
- **WHEN** an installer has no entry in the size list
- **THEN** the run fails instead of skipping the comparison

## ADDED Requirements

### Requirement: Phase 8 Dependency Freeze
Phase 8 MUST NOT add, remove or update a Rust crate. The root and `fuzz` lock files MUST stay unchanged, and the desktop lock file MUST differ only in the name of the desktop package.

#### Scenario: Crate added
- **WHEN** a Phase 8 change adds a crate to the daemon
- **THEN** the comparison with the list of `371` crates fails and names it
