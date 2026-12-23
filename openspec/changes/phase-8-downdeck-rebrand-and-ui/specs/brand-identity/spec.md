# brand-identity Delta Specification

## Purpose
Defines the product's names and identifiers, prevents former names from returning, and governs brand assets, the bundled font and third-party notices on every surface.

## ADDED Requirements

### Requirement: Single Product Identity
Every user-facing string SHALL use the name `Downdeck`. Programs, folders, IPC names, storage keys, headers, cookies, signature domains, environment variables and package names SHALL use `downdeck`, and API keys SHALL start with `ddk_`. Reverse-DNS identifiers MUST start with `io.github.mfayize.downdeck`. The project MUST NOT use an Internet domain that it does not own.

#### Scenario: Former name in tracked content
- **WHEN** a tracked file outside `openspec/changes/archive/` and `docs/benchmarks/` contains a former product name in its content or path
- **THEN** CI fails and names the file

#### Scenario: Guard proves itself
- **WHEN** the guard runs
- **THEN** it first checks that a planted former name is detected, and fails if it is not

#### Scenario: Credential of a development build refused
- **WHEN** a client sends an API key with a former prefix
- **THEN** the daemon answers `401` without a password-hash calculation

### Requirement: No Migration From Development Builds
The product SHALL NOT read, move or delete data, vault entries, native host registrations or receipts of builds with a former name.

#### Scenario: Development data left alone
- **WHEN** Downdeck starts for the first time on a computer with a development installation
- **THEN** it creates its own data folder and changes nothing in the other one

### Requirement: Brand Assets and Icon Set
Application icons SHALL be made from the brand kit's symbol on a cobalt `#1F5FD1` tile. Interface icons SHALL come from one inline set on a `24 × 24` grid that uses `currentColor`. The interface MUST NOT load an icon from the network and MUST NOT present a drawing as another company's official mark.

#### Scenario: Application icon has transparent corners
- **WHEN** the desktop icon is inspected
- **THEN** its four corner pixels are transparent, while the Web maskable icon is opaque to the edge

#### Scenario: Hardcoded icon colour
- **WHEN** an interface icon contains a hexadecimal colour
- **THEN** the icon test fails

### Requirement: Bundled Interface Font
Desktop and Web SHALL load `Manrope` from a local `.woff2` file of at most `40,000 B` with `font-display: swap`. The repository SHALL record the source commit, its SHA-256 and the command that makes the subset. The extension MUST use system fonts.

#### Scenario: Font too large
- **WHEN** the font file exceeds `40,000 B`
- **THEN** the bundle size check fails

#### Scenario: Remote font
- **WHEN** a style sheet refers to a font outside the application's own origin
- **THEN** the security check fails and the CSP blocks the request

### Requirement: Third-Party Notices
Every package that contains the font or icons derived from Feather SHALL contain their licence texts.

#### Scenario: Notice missing
- **WHEN** a build of the desktop application or the Web UI lacks the font licence
- **THEN** the build check fails
