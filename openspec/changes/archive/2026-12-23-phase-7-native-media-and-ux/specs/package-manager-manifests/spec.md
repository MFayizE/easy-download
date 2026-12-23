# package-manager-manifests Specification

## Purpose

Defines the Winget, Scoop, Homebrew-tap and AUR files that the release workflow generates and checks, without publishing them.

## ADDED Requirements

### Requirement: Manifests From Built Artifacts
The release workflow SHALL generate Winget, Scoop, Homebrew-tap and AUR files for each release version. Each SHA-256 MUST be calculated from the artifact built in the same run, and each URL MUST name an artifact of that release.

#### Scenario: Hash mismatch
- **WHEN** a generated hash differs from the matching entry in `SHA256SUMS`
- **THEN** the workflow fails

#### Scenario: Missing artifact
- **WHEN** a manifest refers to an architecture that has no artifact in the run
- **THEN** the workflow fails and names it

### Requirement: Validated Output
Generated files MUST be checked with each package manager's own validator where one runs in CI, and otherwise against its published schema or syntax. Version, URL and hash values MUST be escaped for the output format.

#### Scenario: Invalid manifest
- **WHEN** a generated file lacks a required field or has invalid syntax
- **THEN** the workflow fails

#### Scenario: Hostile version text
- **WHEN** the version input contains quotes, line breaks or shell syntax
- **THEN** generation is refused

### Requirement: No Publishing
The workflow MUST NOT submit, push or publish a manifest, and MUST NOT hold credentials for doing so. The files SHALL be attached to the workflow run. The documentation MUST state that unsigned macOS builds are not eligible for the official Homebrew cask repository.

#### Scenario: Dry run
- **WHEN** the release workflow runs without a tag
- **THEN** the files are attached to the run, and no external repository receives a request
