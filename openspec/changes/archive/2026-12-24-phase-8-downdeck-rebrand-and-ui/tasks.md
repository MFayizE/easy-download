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
- [x] 3.6 (8.2c) New inspector and seven searchable settings sections. Verify: component tests.
- [x] 3.7 (8.2c) Drop Basket of `280 × 184` that can be moved. Verify: window and position tests.
- [x] 3.8 List every former control and its new place in this file. Verify: Architect review.
- [x] 3.9 Playwright smoke test of the built interface with mocked IPC. Verify: light, dark, 720 px and full width.
- **Exit 8.2:** 27 of 27 CI jobs green, Architect sign-off.

  ```bash
  cargo test --workspace
  cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
  npm --prefix apps/desktop test
  npm --prefix apps/desktop run size
  npm --prefix apps/desktop run security:tauri
  ```

### 3.8 Former controls and their new places

The left column lists every control of the interface at commit `cdb9590` (end of Milestone 8.1).

| Former control | New place |
| :--- | :--- |
| **Sidebar** | |
| Collapse or expand sidebar | Sidebar footer, `Ctrl+B`, command palette |
| Queue filters `All`, `Active`, `Queued`, `Paused`, `Completed`, `Failed` | Same place |
| Queue filter `Awaiting Refresh` | Sidebar, named `Needs attention`; hidden while it is empty |
| Category chips, `Ctrl`+click for several | Same place |
| Connection state and *Retry* | Sidebar footer, and the banner while disconnected |
| `Portable` badge (sidebar and status bar) | Same places; the data folder is also in *Settings → About Downdeck* |
| **Toolbar** | |
| *Add URL* | *Add*, `Ctrl+N`, `Ctrl+V`, empty state, command palette |
| *Resume*, *Pause* for the selection | Toolbar while rows are selected, context menu, button in the row, `Space` |
| *Pause all* | Toolbar while nothing is selected, `Ctrl+Shift+P`, command palette |
| Search the history | Toolbar, `Ctrl+F` |
| Duration of the search in `ms` | Removed. It was a measurement for developers, not a control |
| Command palette, drop basket, row height, theme | Toolbar; row height and theme are also in *Settings → General & Appearance* |
| Settings | Sidebar footer, `Ctrl+,`, command palette |
| **Table** | |
| Sort, resize, move and hide columns; header menu | Same place |
| Select one, a range or all | Same place, with the same keys |
| `Enter`, `Space`, `Ctrl+C`, `Delete`, `Shift+Delete` | Same keys, listed on the `F1` sheet |
| Row menu | Same place, with more commands |
| **Command palette** | |
| *Add URL…*, *Pause all*, *Resume all*, four speed limits, silent mode, drop basket, inspector, theme, row height, sidebar, settings, routing rules, scheduler | Same place; *Add URL…* is now *Add download…* |
| **Status bar and messages** | |
| Speed, active limit with its reason, counts, `Metered` | Same place |
| *After queue* (nothing, sleep, shut down) | Status bar, *When the queue is done*; also in *Settings → Routing & Automation* |
| *Undo*, clipboard offer, offer to pause on metered connections, notices | Message stack at the bottom |
| Countdown before sleep or shutdown | Same dialog |
| **Add dialog** | |
| URL, one or several | Smart field, which also accepts magnet links, `curl` commands and streams |
| Import of a copied `curl` command | Smart field; the command is recognized and read there |
| File name, destination folder, *Browse…*, recent folders, request headers | Add dialog: folder, recent folders and file name below the links, headers under *Advanced* |
| *Start paused* | Add dialog, *Advanced*. A note says that a magnet link always starts at once |
| **Inspector** | |
| *Open*, *Reveal*, *Verify*, *Smart Refresh*, *Relink*, *Pause*, *Resume*, *Restart from 0*, *Hand off…*, *Preview in player*, *Extract*, *Cancel*, *Delete…*, *Delete record* | Header: the first four that apply, the rest under *More*. *Reveal* is now *Show in folder*, *Delete…* is *Delete file…*, *Delete record* is *Remove from list* |
| Dock right or bottom, close, resize | Header and upper edge |
| Checksum algorithm, expected checksum, *Check the signature* | Opened by *Verify* |
| `Overview`, `Segments`, `Log` tabs | Same place; the arrow keys also change the tab |
| `Peers` tab | Shown for BitTorrent only |
| `Rules` tab | Removed. It was a placeholder of Milestone 2.5 without a function; rules are in *Settings → Routing & Automation* |
| *Why is this slow?* | `Overview` |
| URL, destination, progress, category, hashes, signature, post-processing, errors, *Copy* | `Overview`, with plain labels |
| `File Presence` | `Overview`, *File*, as a sentence such as *In its folder* |
| `ETag` | `Overview`, *Technical details* |
| *Export receipt…* | `Overview`, now beside *Verify receipt…* |
| **Settings: General & Network** | |
| Default download directory, overflow folder, overwrite existing files | *General & Appearance* |
| Silent mode | *General & Appearance*, tray, command palette |
| Global speed limit, concurrent downloads, connections, HTTP/3, pause on metered connections | *Network & Speed* |
| Write buffer, `SQLite synchronous = FULL` | *Network & Speed*, *Advanced* |
| **Settings: other former tabs** | |
| *Routing Rules*: list, order, editor, test | *Routing & Automation* |
| *Scheduler & Throttling*: weekly grid, profiles, adaptive throttling | *Network & Speed*, *Weekly schedule* |
| *Automation*: sibling checksums, extraction, delete archive after extraction, webhooks | *Routing & Automation*. A webhook can now also be removed |
| *Automation*: program after completion and its arguments | *Routing & Automation*, *Advanced* |
| *Automation*: local antivirus, VirusTotal and its key | *Security & Trust*, *Virus checks* |
| *Automation*: media player | *Browser & Media* |
| *Automation*: clipboard monitor | *General & Appearance* |
| *DoH, VPN & Protocols*: DNS, bootstrap addresses, interface, kill switch | *Network & Speed* |
| *DoH, VPN & Protocols*: eight write-only secrets | *Security & Trust*, *Credential vault* |
| *DoH, VPN & Protocols*: SFTP host key approval (TOFU) | *Security & Trust*, *Advanced* |
| *Browser Integration*: status, *Preview install plan (all)*, *Repair*, *Uninstall* | *Browser & Media*, *Browser extension*; the plan is behind *Connect browsers…*, *Uninstall* is now *Disconnect* |
| *Media & Sidecars*, and the dialog that installs the tools | *Browser & Media*, *Media tools* |
| *Signing Keys* | *Security & Trust* |
| *Saved Remotes*, API keys and TLS pins | *Saved Remotes* |
| *Portable & About*: versions, portable mode, updates, *Open installer* | *About Downdeck* |
| **Drop Basket** | |
| Drop or paste a link, speed, recent downloads, close | Same window, now `280 × 184`; it shows five downloads and moves by its header |
| **Dialogs** | |
| Smart Refresh, Relink, Hand off, delete confirmation | Same dialogs, with one focus trap |

New in this milestone: *Resume all* and *Hand off* in the toolbar, *Open*, *Show in folder*, *Smart Refresh*, *Relink* and *Hand off* in the row menu, the `F1` sheet, *Verify receipt…*, torrent and Metalink files, checksum and allowed mirror hosts when adding, the first-run card, and the search in the settings.

## 4. Milestone 8.3 — Web UI, extension and terminal

- [x] 4.1 Web layout below 720 px, confirmation before removal, slow-download explanation and receipt export. Verify: `web-e2e` in Chromium and Firefox behind all three proxy styles.
- [x] 4.2 Extension popup, options page and LinkGrabber. Verify: `R-1` to `R-14` and both browser suites.
- [x] 4.3 Terminal theme with `NO_COLOR`. Verify: the `T40` sanitizer tests still pass.
- **Exit 8.3:** 27 of 27 CI jobs green, Architect sign-off.

  ```bash
  npm --prefix apps/web test
  npm --prefix apps/extension test
  cargo test -p dm-cli
  ```

## 5. Milestone 8.4 — Exit

- [x] 5.1 Accessibility audit: focus, `F1`, reduced motion, forced colours and contrast on every surface. Check of the real Windows window. Results: `docs/benchmarks/phase-8-downdeck-baseline.md` §4 and §5.
- [x] 5.2 Six-target `release.yml` dry run. Verify: growth of every installer at most `320,000 B`.
- [x] 5.3 Image limits: `amd64` at most `60,000,000 B`, `arm64` at most `49,000,000 B`.
- [x] 5.4 Run `openspec-verify-change`. Verify: no critical issue.
- [x] 5.5 Archive the change. The Architect signed off Phase 8 on 2026-12-24 (10/10).
- **Exit 8.4:** the Architect signs off Phase 8.

  ```bash
  openspec validate --all --strict
  gh workflow run release.yml
  ```
