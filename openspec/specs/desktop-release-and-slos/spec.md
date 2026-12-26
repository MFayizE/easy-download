# desktop-release-and-slos Specification

## Purpose

Define the tag-triggered, least-privilege, SHA-pinned release pipeline with provenance and size gate, the PR `frontend-ci` quality and security gates, and the empirical desktop SLO measurement and reporting.

## Requirements

### Requirement: Tag-Triggered Least-Privilege Release Workflow
`.github/workflows/release.yml` SHALL run only on version tags, default to no permissions with per-job minimal grants, pin every third-party action to a full commit SHA, and build MSI and NSIS (Windows), DMG (macOS arm64 and x64), and AppImage, DEB, and RPM (Linux) installers that bundle the `downdeck-daemon` sidecar.

#### Scenario: Workflow policy is machine-checked
- **WHEN** CI parses `release.yml`
- **THEN** workflow-level `permissions` MUST be empty, every `uses:` MUST be a 40-character SHA, and no job MUST grant `write` permissions beyond those it needs

#### Scenario: All installer kinds are produced
- **WHEN** a release tag build completes on all matrix runners
- **THEN** MSI, NSIS, DMG, AppImage, DEB, and RPM artifacts MUST exist, and Windows ARM64 and Linux ARM64 MUST be reported as built or explicitly skipped

#### Scenario: Untagged push does not release
- **WHEN** a commit is pushed to `main` or a pull request is opened
- **THEN** `release.yml` MUST NOT run or publish anything

### Requirement: Release Waits for CI
A release MUST NOT build or publish anything before the run of `ci.yml` for the push of the same commit to `main` is green. Runs of pull requests do not count, because their workflow file may come from a fork. A dry run publishes nothing and does not wait.

#### Scenario: CI still runs
- **WHEN** a version tag is pushed while the CI run of its commit is not finished
- **THEN** the release waits, and starts to build after the run is green

#### Scenario: CI is red or missing
- **WHEN** the CI run of the tagged commit is red for ten minutes, or there is none on `main`
- **THEN** the release stops with an error that names the commit, and no installer, image or draft is made

### Requirement: Checksums and SLSA Build Provenance
Each release SHALL publish a `SHA256SUMS` file covering every installer and an `actions/attest` SLSA build provenance attestation for the artifacts. Signing material MUST come only from a protected environment, and until certificates exist (pre-v1.0) builds MUST ship without the signature of an identity, and the release notes MUST say so. A version is published as a full release from 0.2.0 on. macOS apps MUST carry an ad-hoc signature that seals the whole bundle, because macOS calls an unsealed download damaged on Apple silicon and offers no way to open it.

#### Scenario: Checksums verify
- **WHEN** `sha256sum -c SHA256SUMS` runs on the downloaded release assets
- **THEN** every listed file MUST verify

#### Scenario: Attestation verifies
- **WHEN** `gh attestation verify` runs against a published installer
- **THEN** it MUST succeed and identify this repository's `release.yml` workflow at the tagged commit

#### Scenario: macOS app is sealed
- **WHEN** `release.yml` has built a macOS app
- **THEN** `codesign --verify --deep --strict` MUST succeed and report an ad-hoc signature with sealed resources

#### Scenario: Missing signing secrets do not leak or fake trust
- **WHEN** signing secrets are unavailable
- **THEN** the build MUST complete unsigned, the release notes MUST name the missing signature, and the build MUST NOT print or substitute any secret

### Requirement: Compressed Installer Size Gate
The release pipeline SHALL fail if any compressed installer for any platform is `20 MB` or larger, reporting each installer's exact byte size, and the gate MUST run before any asset is published.

#### Scenario: Oversize installer blocks the release
- **WHEN** an installer is `20,000,000` bytes or larger
- **THEN** the size-gate job MUST fail and the publish job MUST NOT run

#### Scenario: Sizes are reported verbatim
- **WHEN** the gate passes
- **THEN** the job log and `docs/benchmarks/phase-2-desktop.md` MUST list every installer with its exact byte count

### Requirement: Frontend CI Gate on Every Pull Request
`ci.yml` SHALL include a `frontend-ci` job running `tsc --noEmit` type checking, lint, unit tests, `vite build` with bundle-size limits, `npm audit --audit-level=high`, and Tauri security assertions, using `npm ci --ignore-scripts` and a committed lockfile. Any failure MUST fail the pull request.

#### Scenario: Type error fails CI
- **WHEN** a TypeScript type error is introduced
- **THEN** `frontend-ci` MUST fail at the type-check step

#### Scenario: High advisory fails CI
- **WHEN** `npm audit --audit-level=high` reports a high or critical advisory
- **THEN** `frontend-ci` MUST fail

#### Scenario: Weakened Tauri security config fails CI
- **WHEN** a change adds `data:` or `blob:` to `script-src`, `'unsafe-inline'` outside `style-src-attr`, an `http:*`, `fs:*`, `shell:*`, `dialog:*`, `opener:*`, or `updater:*` capability, an `@tauri-apps/plugin-*` npm package, or `tauri-plugin-http`
- **THEN** the security assertion step MUST fail with the offending identifier

### Requirement: Empirical Desktop SLO Verification and Reporting
Before Phase 2 exit, tray-idle RSS (`< 40 MB`), active RSS (`< 180 MB`), installer size (`< 20 MB`), and `60 fps` scrolling at 50,000 rows SHALL be measured on Windows, macOS, and Linux and recorded verbatim with hardware details in `docs/benchmarks/phase-2-desktop.md`. Unmeasurable metrics MUST be stated as unmeasured, never estimated.

#### Scenario: Report is verbatim and complete
- **WHEN** the Phase 2 benchmark report is reviewed
- **THEN** each SLO MUST have a raw measurement, platform, hardware, and pass or fail, and any gap MUST be stated explicitly

#### Scenario: Failing SLO blocks archive
- **WHEN** any measured SLO is outside its budget
- **THEN** the change MUST NOT be archived until it is fixed or the Architect records an approved deviation

#### Scenario: Banned crates are re-verified at release
- **WHEN** the release workflow runs
- **THEN** it MUST re-run the desktop `cargo deny check` and zero-match `ring`, `reqwest`, `openssl`, and `native-tls` assertions on all Tier-1 targets before building installers
