# Design: Phase 8 — Downdeck Rebrand & Complete UI/UX Overhaul

> **Status:** LOCKED on 2026-12-24. Milestones start one at a time. Each ends with green CI and the Architect's sign-off.

## 1. Context

Phases 0 to 7 are complete and no release was ever tagged. The rename is therefore a clean break: no fallback paths, no aliases and no migration. The internal crate names `dm-*` carry no brand and stay.

## 2. Locked rulings

| ID | Decision |
| :--- | :--- |
| `R-8.1` | The project does not own a `downdeck` domain and MUST NOT claim one. Reverse-DNS identifiers use the owner's GitHub Pages name `mfayize.github.io`. |
| `R-8.2` | Desktop verifies receipts with one short run of its bundled daemon: `downdeck-daemon verify-receipt --json <receipt> [--file <file>] [--signer <public key>]`. No crate and no route is added. The web view sends no path. |
| `R-8.3` | Light status colours are `#0f7050`, `#945700` and `#bd2f25`. The brand kit's own values fail WCAG AA on selected rows or on white. |
| `R-8.4` | Installers may grow by at most `320,000 B` over Phase 7. The ceilings of `20,000,000 B` (nine native installers) and `120,000,000 B` (two AppImages) stay. |
| `R-8.5` | `Manrope` is bundled as a Latin subset of at most `40,000 B` in Desktop and Web. The extension keeps system fonts. |

## 3. Identifiers

| Surface | Value |
| :--- | :--- |
| Repository / image | `MFayizE/downdeck` / `ghcr.io/mfayize/downdeck` |
| Programs | `downdeck`, `downdeck-daemon`, `downdeck-desktop`, `downdeck-native-host`, `downdeck-plugin-host` |
| Tauri bundle | `io.github.mfayize.downdeck` |
| Native messaging host | `io.github.mfayize.downdeck.native_host` |
| Vault service / metered queue | `io.github.mfayize.downdeck.vault` / `io.github.mfayize.downdeck.metered` |
| Firefox add-on | `downdeck@mfayize.github.io` |
| Data folder / database | `downdeck` / `downdeck.db` |
| IPC | `\\.\pipe\downdeck-…`, socket fallback `/tmp/dd-…` |
| API key / cookie / header | `ddk_<id8>_<secret>` / `__Host-downdeck_session[_<suffix>]` / `X-Downdeck-CSRF` |
| Files | `.ddpart`, `.downdeck-receipt.json` |
| Signature domains | `downdeck-receipt-v1`, `downdeck-receipt/1`, `downdeck-plugin-manifest-v1` |
| WASM exports | `downdeck_alloc`, `downdeck_extract`, `downdeck_post_hook` |
| Environment | `DOWNDECK_*` |

**Consequences**

- A signature domain or WASM export is part of what is signed or linked. The example plugins were therefore built again from their `.wat` sources and signed again with the test key. Plugins and receipts from development builds are refused.
- On Windows, the per-user program folder `%LOCALAPPDATA%\Downdeck` and the data folder `%LOCALAPPDATA%\downdeck` are the same directory, because Windows ignores case. The uninstaller deletes only the files it installed, so user data stays.
- The guard `.github/ci/check-old-names.sh` searches the content and the path of every tracked file. Only the OpenSpec archive and `docs/benchmarks/` are exempt, because they are history. The guard proves in each run that it detects a planted name.

## 4. Visual system

- `apps/desktop/src/styles/tokens.css` is the only source of colours. The Web file is identical byte for byte; the extension file is an exact subset.
- Both dark blocks (`[data-theme="dark"]` and `prefers-color-scheme: dark`) carry the same values, and a test compares them.
- The contrast test covers 24 pairs in two themes, 48 checks: the 15 existing pairs, four status colours on hovered and selected rows, and text on a hovered primary button.
- Icons share a `24 × 24` grid and `currentColor`. The stroke is `1.75` at the default `20 px`, and `2.25` at `16 px`, because `1.75` would be only `1.17 px` wide there.
- `BrandMark` draws the symbol inline with `--accent`. The cobalt of the kit reaches only `2.96:1` on the dark surface.
- The kit contains no font. The subset is made from `google/fonts` at a pinned commit; its checksum, command and licence are in the repository. The font is imported from CSS, so Vite gives it a hashed name: it can be cached and works below a base path. `assetsInlineLimit` is `0`, because the CSP forbids `data:` fonts.
- macOS receives a monochrome template tray icon. Windows and Linux receive the coloured tile: they have no template icons, and the theme that Tauri reports belongs to the application, not to the taskbar.

## 5. Desktop boundaries (`M8.2`)

- New commands: `get_app_info`, `enqueue_torrent_file`, `enqueue_metalink_file`, `inspect_stream`, `enqueue_stream`, `verify_receipt_file`. Commands that need a file open the picker in Rust and read with the existing size limits.
- `drop-basket.json` gains exactly `core:window:allow-start-dragging`.
- `tasks.md` lists every control of the current interface and its new place, as proof that no feature is lost.

## 6. Risks

| Risk | Mitigation |
| :--- | :--- |
| A former name survives in a rarely used path | Content and path guard in CI with a planted violation in each run |
| The rename changes behaviour | `M8.1a` contains no visual change and runs the whole test suite |
| Pinned URLs fail until the owner renames the repository | Reported to the owner. Nothing is published before the first release tag |
| Font and icons raise installer or image size | Font limit in the size gate, growth limit in `release.yml`, image limits in `container-ci` |
| Dark or light values drift | Parity and contrast tests |

Image limits of this phase: `60,000,000 B` for both platforms, and `49,000,000 B` for `linux/arm64`. The second one replaces the `48,504,871 B` of Phase 7. It was raised after `M8.1`, whose image had `48,452,388 B`, so that new functions fit without a removal elsewhere. The limits of the programs stay as they are.

## 7. Dependencies

Feature flags stay as they are: `quinn` (`default-features = false`, `runtime-tokio`, `rustls-aws-lc-rs`, `platform-verifier`, `bloom`), `hyper-rustls` (`default-features = false`, `aws-lc-rs`, `http1`, `http2`, `rustls-platform-verifier`, `tls12`, `logging`) and `rusqlite` (`bundled`). The root and `fuzz` lock files do not change. In the desktop lock file only the package name changes. `computed_blake3` is still stored in the `Verifying` to `Finalizing` transaction before the atomic rename.
