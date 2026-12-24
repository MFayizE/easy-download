# Proposal: Phase 8 — Downdeck Rebrand & Complete UI/UX Overhaul

> **Status:** APPROVED by the Architect on 2026-12-24 with the rulings in `design.md` §2. Baseline: commit `ce66aa3`, no public release tag.

## Why

The product works, but it looks like a prototype and its working name is descriptive, so it cannot be protected or found. No version has been published yet. This is the last moment at which every identifier can change without migration code.

The user interfaces also grew one phase at a time. The desktop shell is one component of more than 2,000 lines, settings are spread over ten overlapping tabs, the Web UI hides its filters on phones, and the extension ships no icon at all.

Phase 8 gives the product one name, one visual system and one calm layout on every surface, without removing a feature and without adding a Rust dependency.

## What Changes

- **`M8.1a` Rename.** Every product string, binary, data folder, IPC name, API key prefix, cookie, header, storage key, signature domain, WASM export, environment variable, unit, manifest and URL uses `Downdeck` / `downdeck`. **BREAKING** for development installations: nothing is migrated. A CI check refuses the former name.
- **`M8.1b` Brand assets.** New colour tokens with 48 contrast checks, application, tray, Web and extension icons, one icon set, the brand mark, a local `Manrope` subset and new README images.
- **`M8.2` Desktop.** Missing Rust commands, a smaller shell, a shared set of controls, a new sidebar, toolbar and table, one smart add dialog, a tidy inspector, seven searchable settings sections and a larger Drop Basket that can be moved.
- **`M8.3` Web UI, extension and terminal.** A usable phone layout, a calm popup, readable options, and a terminal theme that respects `NO_COLOR`.
- **`M8.4` Exit.** Accessibility audit, six-target release dry run, verification and archive.

No `/v1` route is added, removed or reclassified. `POLICY_ROWS` stays at 72.

## Capabilities

### New Capabilities

- `brand-identity`: product identifiers, the guard against former names, brand assets, the bundled font and third-party notices.

### Modified Capabilities

- `workspace-and-ci`: installer growth limit for Phase 8 and an unchanged dependency baseline.
- `high-density-download-ui`: 48 contrast checks, identical dark blocks, smart add, settings sections, empty state, shortcut sheet and Drop Basket size.
- `tauri-desktop-shell`: commands that never take a path from the web view, receipt verification through the bundled daemon, and one added Drop Basket permission.
- `remote-web-ui`: a separate maskable icon, a phone layout, and confirmation before removal.
- `extension-release-and-security-gates`: declared extension icons.
- `stream-sniffer-and-linkgrabber-v2`: a popup with real switches and setup guidance.
- `cli-remote-and-tui`: terminal theme and `NO_COLOR`.
- `signature-and-provenance`: `downdeck-daemon verify-receipt`.
- `container-and-systemd-packaging`: image name, folders and image size limits.

## Impact

- **Architecture decisions:** ADR-001 to ADR-009 are unchanged. ADR-012 (native host name and marker), ADR-028 (API key prefix, cookie and header names), ADR-032 (plugin exports and signature domain), ADR-037 (MCP server name) and ADR-039 (receipt domain) keep their decisions and use the new names. ADR-040 records Phase 8.
- **Budgets:** the SLOs of `docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md` stay: installers `< 20,000,000 B`, tray idle `< 40 MB`, active window `< 180 MB`, daemon idle `< 25 MB`. Installers may grow by at most `320,000 B` over Phase 7.
- **Dependencies:** no Rust crate is added. The Linux daemon stays at 371 crates and the CLI at 193.
- **Owner steps outside this repository:** rename the GitHub repository, store the production minisign public key, and remove old development installations.

## Non-Goals

- Migrating data, keys, registrations or settings from a development build with the former name.
- Claiming an Internet domain that the project does not own.
- Changing any protocol, the storage format, access classes or default limits.
- A custom title bar, onboarding carousel, theme marketplace, gradients, blur or remote fonts.
- New extension permissions, content scripts or a service worker in the Web UI.
- Publishing a release or changing repository visibility.
