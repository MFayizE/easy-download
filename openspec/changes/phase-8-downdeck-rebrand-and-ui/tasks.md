# Tasks: Phase 8 — Downdeck Rebrand & Complete UI/UX Overhaul

## 1. Milestone 8.1a — Rename

- [x] 1.1 Ignore the brand kit archive. Verify: `git check-ignore Downdeck-Brand-Kit.zip`.
- [x] 1.2 Write this change and amend `docs/design/MASTER.md`. Verify: `openspec validate --all --strict`.
- [x] 1.3 Rename every identifier of `design.md` §3 in crates, apps, workflows, packaging, docs and living specs. Verify: `cargo test --workspace` and all frontend suites.
- [x] 1.4 Build and sign the example plugins again. Verify: `cargo test -p dm-plugins --all-features`.
- [x] 1.5 Regenerate the MCP snapshots. Verify: `cargo test -p dm-cli mcp`.
- [x] 1.6 Add the guard against former names to CI. Verify: `bash .github/ci/check-old-names.sh`.
- [x] 1.7 Compare installers with Phase 7 and a limit of `320,000 B`. Verify: `.github/ci/phase-7-installer-sizes.txt` is the only size list.

## 2. Milestone 8.1b — Brand assets

- [x] 2.1 New tokens in all three applications. Verify: 48 contrast checks, equal dark blocks and `tokens:parity`.
- [x] 2.2 Desktop icons and tray icons. Verify: sizes and transparent corners checked, `cargo test` in `src-tauri`.
- [x] 2.3 Web icons with a separate maskable image. Verify: `npm run security` and `npm run size` in `apps/web`.
- [x] 2.4 Extension icons in the manifest. Verify: `npm run security` in `apps/extension`.
- [x] 2.5 One icon set and `BrandMark` in the desktop sidebar, Web login and header, and extension popup. Verify: component tests.
- [x] 2.6 `Manrope` subset of at most `40,000 B` with its source, checksum, command and licence. Verify: size gate and a licence file in every package.
- [x] 2.7 New social preview and README banner with outlined text. Verify: no live text in either image.
- **Exit 8.1:** both commits pushed, 27 of 27 CI jobs green, Architect sign-off.

  ```bash
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny check
  bash .github/ci/check-old-names.sh
  openspec validate --all --strict
  ```

## 3. Milestone 8.2 — Desktop

- [x] 3.1 (8.2a) Rust commands of `design.md` §5, `expectedChecksum` and `allowedHosts` in the add command, `firstRunDismissed`, and `downdeck-daemon verify-receipt`. Verify: `secret_leak.rs` and `npm run security:tauri`.
- [x] 3.2 (8.2a) Add `core:window:allow-start-dragging` for the Drop Basket only. Verify: negative test in `check-tauri-security.test.mjs`.
- [x] 3.3 (8.2a) Split `App.svelte` into shell components with shared controls and one focus trap. Verify: focus is trapped and returned in every dialog.
- [x] 3.4 (8.2b) New sidebar, toolbar, table, context menu, empty state and first-run card. Verify: component tests.
- [x] 3.5 (8.2b) One smart add dialog for links, batches, magnets, torrent and Metalink files, `curl` commands and streams. Verify: one test for each kind of input.
- [ ] 3.6 (8.2c) New inspector and seven searchable settings sections. Verify: component tests.
- [ ] 3.7 (8.2c) Drop Basket of `280 × 184` that can be moved. Verify: window and position tests.
- [ ] 3.8 List every former control and its new place in this file. Verify: Architect review.
- [ ] 3.9 Playwright smoke test of the built interface with mocked IPC. Verify: light, dark, 720 px and full width.
- **Exit 8.2:** 27 of 27 CI jobs green, Architect sign-off.

  ```bash
  cargo test --workspace
  cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
  npm --prefix apps/desktop test
  npm --prefix apps/desktop run size
  npm --prefix apps/desktop run security:tauri
  ```

## 4. Milestone 8.3 — Web UI, extension and terminal

- [ ] 4.1 Web layout below 720 px, confirmation before removal, slow-download explanation and receipt export. Verify: `web-e2e` in Chromium and Firefox behind all three proxy styles.
- [ ] 4.2 Extension popup, options page and LinkGrabber. Verify: `R-1` to `R-14` and both browser suites.
- [ ] 4.3 Terminal theme with `NO_COLOR`. Verify: the `T40` sanitizer tests still pass.
- **Exit 8.3:** 27 of 27 CI jobs green, Architect sign-off.

  ```bash
  npm --prefix apps/web test
  npm --prefix apps/extension test
  cargo test -p dm-cli
  ```

## 5. Milestone 8.4 — Exit

- [ ] 5.1 Accessibility audit: focus, `F1`, reduced motion, forced colours and contrast on every surface.
- [ ] 5.2 Six-target `release.yml` dry run. Verify: growth of every installer at most `320,000 B`.
- [ ] 5.3 Image limits: `amd64` at most `60,000,000 B`, `arm64` at most `49,000,000 B`.
- [ ] 5.4 Run `openspec-verify-change`. Verify: no critical issue.
- **Exit 8.4:** the Architect signs off Phase 8.

  ```bash
  openspec validate --all --strict
  gh workflow run release.yml
  ```
