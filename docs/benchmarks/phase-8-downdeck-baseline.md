# Phase 8 Empirical Baseline — Downdeck Rebrand and User Interface (Milestones 8.1–8.4)

> **Status:** Phase 8 is signed off and archived (2026-12-24). No release tag exists.

Figures come from commit `5bdf42e`: CI run [`51520313810`](https://github.com/MFayizE/easy-download/actions/runs/51520313810) and release dry run [`51520329363`](https://github.com/MFayizE/easy-download/actions/runs/51520329363), unless a line says otherwise. Phase 7 = release dry run `51376261919` (`e04fcfb`). `B` are bytes, `MB` are 1,000,000 bytes.

**Final commit `19360fc`:** CI run [`51528685470`](https://github.com/MFayizE/easy-download/actions/runs/51528685470), `27/27` jobs green, and release dry run [`51528696660`](https://github.com/MFayizE/easy-download/actions/runs/51528696660), green for all six targets: 10 of 10 jobs, the two publishing jobs are skipped without a tag. After `5bdf42e` only documents and one test changed. The 11 installers of this run grew by `106,496 B` to `244,041 B` over Phase 7. Against §2 they differ by at most `43 B`, except the Windows x64 `.exe` (`8,588,726 B`, `10,653 B` more), because installers are not byte-identical from run to run.

**Architect Phase 8 exit sign-off: 2026-12-24, 10/10. The change is archived** as `openspec/changes/archive/2026-12-24-phase-8-downdeck-rebrand-and-ui`. Rulings: the seven open suggestions in §8 and the limits in §9 are accepted.

---

## 1. Every target

| Metric | Target | Result | Met | Source |
| :--- | :--- | :--- | :---: | :--- |
| Installer growth over Phase 7 | `<= 320,000 B` each | largest `+244,045 B` (macos-aarch64 .dmg) | yes | `release.yml`, §2 |
| Native installers (9) | `< 20,000,000 B` each | largest `14,281,539 B` (linux-x86_64 .rpm) | yes | `release.yml`, §2 |
| AppImages (2) | `< 120,000,000 B` each | largest `91,605,496 B` (linux-x86_64 .AppImage) | yes | `release.yml`, §2 |
| `arm64` image, unpacked | `<= 49,000,000 B` | `48,583,460 B` (Phase 7: `48,381,383 B`) | yes | `container-ci` |
| `amd64` image, unpacked | `<= 60,000,000 B` | `41,871,190 B` (Phase 7: `41,710,729 B`) | yes | `container-ci` |
| `downdeck-daemon`, default, `dist` | `<= 23,000,000 B` | `22,514,176 B` | yes | `remote-ci` |
| `downdeck-daemon`, `remote,web-ui`, `dist` | `<= 24,000,000 B` | `23,370,624 B` | yes | `remote-ci` |
| `downdeck`, `dist` | `<= 8,000,000 B` | `7,409,704 B` | yes | `remote-ci` |
| Desktop JS, gzip | `<= 120,000 B` | `106,117 B` | yes | `frontend-ci` |
| Desktop CSS, gzip | `<= 20,000 B` | `8,286 B` | yes | `frontend-ci` |
| Web UI JS, gzip | `<= 120,000 B` | `50,660 B` | yes | `web-ci` |
| Web UI CSS, gzip | `<= 20,000 B` | `4,641 B` | yes | `web-ci` |
| Web UI, all files, raw | `<= 400,000 B` | `232,530 B` | yes | `web-ci` |
| Web UI, reproducible | same SHA-256 on both builds | `8b102f15bb6c86560a01e6f431074ed7c1ae592c9ca0678aa05cfc99df296f0e` | yes | `web-ci` |
| Extension popup JS, gzip | `<= 40 KiB` (`40,960 B`) | `32,098 B` | yes | `extension-ci` |
| Extension zips | `<= 250 KiB` (`256,000 B`) each | Chrome `73,166 B`, Firefox `73,244 B` | yes | `extension-ci` |
| Bundled font | one file, `<= 40,000 B` | `Manrope-Variable.woff2`, `25,076 B` | yes | size gates of Desktop and Web |
| Contrast | 48 checks | 48 pass | yes | `check-tokens.test.mjs` |
| Dark blocks and shared files are equal | byte for byte | equal | yes | `check-tokens.test.mjs`, `tokens:parity` of Web and extension |
| Former product names | 0 in tracked files | 0 | yes | `check-old-names.sh` |
| New Rust crates | 0 | root and `fuzz` lock files unchanged; Desktop lock: only the package name; daemon on Linux x64: 371 crates | yes | `git diff ce66aa3`, `arch-audit` |
| `POLICY_ROWS` | 72 | 72 | yes | `remote-ci` |
| CSP | unchanged | identical in Desktop, Web and extension | yes | the three security gates |
| Extension permissions | unchanged | unchanged | yes | `check-extension-security.mjs` |
| Window visible after start | informative | 0.3 s, and 1.6 s when Windows runs the program for the first time | – | §5 |
| Memory in the tray | `< 40 MB` | `9.2 MB` | yes | §5 |
| Memory with a window, 4 transfers | `< 180 MB` | `106 MB` | yes | §5 |

## 2. Installers against Phase 7

| Installer | Phase 7 | Phase 8 | Change | Limit of the change | Size limit |
| :--- | ---: | ---: | ---: | ---: | ---: |
| windows-x86_64 `.exe` | `8,463,804` | **`8,578,073`** | `+114,269` | `+320,000` | `20,000,000` |
| windows-x86_64 `.msi` | `11,702,272` | **`11,849,728`** | `+147,456` | `+320,000` | `20,000,000` |
| windows-aarch64 `.exe` | `7,537,560` | **`7,661,377`** | `+123,817` | `+320,000` | `20,000,000` |
| macos-x86_64 `.dmg` | `12,086,857` | **`12,325,325`** | `+238,468` | `+320,000` | `20,000,000` |
| macos-aarch64 `.dmg` | `10,973,040` | **`11,217,085`** | `+244,045` | `+320,000` | `20,000,000` |
| linux-x86_64 `.deb` | `14,129,466` | **`14,275,202`** | `+145,736` | `+320,000` | `20,000,000` |
| linux-x86_64 `.rpm` | `14,136,979` | **`14,281,539`** | `+144,560` | `+320,000` | `20,000,000` |
| linux-x86_64 `.AppImage` | `91,470,328` | **`91,605,496`** | `+135,168` | `+320,000` | `120,000,000` |
| linux-aarch64 `.deb` | `13,520,848` | **`13,663,092`** | `+142,244` | `+320,000` | `20,000,000` |
| linux-aarch64 `.rpm` | `13,523,849` | **`13,669,509`** | `+145,660` | `+320,000` | `20,000,000` |
| linux-aarch64 `.AppImage` | `89,033,224` | **`89,139,720`** | `+106,496` | `+320,000` | `120,000,000` |

`release.yml` compares every installer with `.github/ci/phase-7-installer-sizes.txt`. Since this milestone it also fails when a kind of installer is missing, because a missing file would escape the comparison.

## 3. Licences of the font and the icons in what is shipped

Opened after the dry run, not only looked up in the configuration. `Manrope-OFL.txt` has `4,387 B`, `Feather-MIT.txt` has `1,082 B`.

| What | `Manrope-OFL.txt` | `Feather-MIT.txt` |
| :--- | :---: | :---: |
| 11 installers: `.exe` ×2, `.msi`, `.dmg` ×2, `.deb` ×2, `.rpm` ×2, `.AppImage` ×2 | yes, all | yes, all |
| 6 portable archives | yes, all | yes, all |
| `dist-chrome.zip`, `dist-firefox.zip`, `sources-firefox.zip` | not needed, no font inside | yes, all |
| Container image, both platforms (`/usr/share/doc/downdeck/licenses`) | yes, `check-runtime-image.sh` | yes |
| Web UI inside the daemon (`/licenses/…`) | yes, `dm-ipc` test `web_ui` | yes |

The text in each package is equal to the text in the repository.

## 4. Accessibility

A real Chromium opened 12 views of the desktop interface, the Web UI (sign-in, list, add, settings) at 1,200 and 390 px, and the popup, options and LinkGrabber pages of the extension.

| Check | Desktop | Web UI | Extension |
| :--- | :--- | :--- | :--- |
| Controls without an accessible name | 0 | 0 | 0 |
| Focused controls without a visible ring | 0 after the fix of the command palette | 0 | 0 |
| Dialogs keep the focus and give it back | yes, `Tab` and `Shift+Tab`, `Esc` | yes | no modal dialog |
| `F1` opens the shortcut sheet | yes, also in the real window | not offered: `Ctrl` keys belong to the browser | not offered |
| Movement with `prefers-reduced-motion` | none | none | none |
| Buttons and icons in forced colours | legible after the fix below | legible after the fix below | legible after the fix below |
| Contrast of the tokens | 48 of 48 | same file | exact subset |

`apps/desktop/e2e/smoke.mjs` now repeats the checks of ring, movement and forced colours in CI. Checkboxes in rows are `13 × 13 px` native controls; the whole row is clickable, so this falls under the spacing exception of WCAG 2.5.8.

## 5. The real Windows window

Windows 11 Home 26300, one monitor at 100 %, WebView2 `159.0.4402.72`. The programs were started with `--portable` on an empty scratch folder. The installed older version of the owner and its data folder were not touched.

| What was looked at | Result |
| :--- | :--- |
| Messages in the console, violations of the CSP | none, in every session |
| `Manrope-Variable.woff2` | loaded from the bundle in both windows; the numbers use the system's monospace font, as designed |
| Light and dark theme, 720 × 480 (smallest size) and 1,280 × 760 | correct, nothing cut off, no sideways scrolling |
| `F1`, `Esc` | the sheet opens with the focus inside; the focus returns to the list |
| Live list | downloads added with `downdeck add` appear at once, running and paused. When one download is paused and the next one starts, the "Active" view shows the new one |
| Close to the tray | the window and all WebView2 processes end; a left click on the icon brings a working window back |
| Tray icon | the coloured tile, visible on a dark taskbar, clean corners. At 16 px the strokes are soft, as in the 16 px picture of the brand kit |
| Tray menu | "Show Downdeck", "Pause all", "Resume all", "Silent mode" (check mark, saved), "Quit" (the daemon goes on), "Quit and stop daemon": all six were used |
| "Quit and stop daemon" | no process, no new registry key and no new folder left behind |
| Drop Basket | opens, `280 × 184`, five recent links fit, bundled font, follows the theme at once, moves when its header is dragged, `Esc` closes it |
| File dialogs of Windows | torrent, Metalink, receipt and folder open; cancelling returns `{ cancelled: true }`, or `{ path: null }` for the folder, without an error |

| Memory (private working set of the desktop app, the daemon and WebView2, the method of Phases 2 and 4) | Limit | Result |
| :--- | ---: | ---: |
| In the tray, no window, no transfer | `40 MB` | `9.2 MB` |
| Window open, 4 transfers, 13 downloads in the list | `180 MB` | `106 MB`, at most `110 MB` |

The raw sum of the working sets counts the shared pages of WebView2 several times: `65 MB` in the tray, about `510 MB` with a window. The list of 50,000 downloads of Phase 2 was not measured again.

Three builds were used, because defects were fixed in between: the artifact of run `51507331726` (dialogs, tray menu, smallest size, both themes), a local build of commit `9640440` (basket with five links, dragging, theme of the basket, tray icon) and the artifact of run `51520329363` (start, live list, basket, closing to the tray, all of the tray menu except the three pause and silent items, memory).

## 6. What runs where

| Surface | CI job | What runs |
| :--- | :--- | :--- |
| Desktop | `frontend-ci` | 333 unit tests; `smoke.mjs`: 19 scenes in a real Chromium with a mocked backend |
| Desktop, Rust side | `desktop-rust` on five systems | commands, file pickers without a path from the web view, receipt check with the real daemon program |
| Web UI | `web-ci`, `web-e2e` | 125 unit tests; Chromium and Firefox at `/` and behind two kinds of proxy, also at 390 px |
| Extension | `extension-ci`, `extension-e2e-*` | 170 unit tests; Chromium and Firefox with the real native host and daemon |
| Terminal | `test-matrix` on five systems | theme, `NO_COLOR`, hostile names in every mode, receipts: same verdict as the desktop check |
| Container | `container-ci` on `amd64` and `arm64` | hardened start, sizes, notices, `SIGTERM` |

**CI does not drive the finished desktop window.** §5 was done by hand on one computer.

## 7. Found and fixed in Milestone 8.4

Found in the real window, by the audit in a real browser, by two independent reviews of all ten delta specs, or by a third review of the fixes.

**Defects that a user meets**

1. **Switching the Drop Basket on froze the application** (since Phase 2). The command created a window on the main thread, which cannot work on Windows. It now runs outside of the main thread, and `check-tauri-security.mjs` refuses such commands.
2. **Downloads added by another program did not appear in the desktop list** (since Phase 2). The counters changed, but the list stayed as it was until the user did something. The list is now read again when the shown view has a download that it does not list. The keyboard cursor stays on its download, and removed rows do not come back while "Undo" is offered.
3. **Buttons without a legend in the contrast themes of Windows.** "Add", "Save" and "Delete" had text in the colour of the button. Icons on selected rows were hardly visible, and a paused hour in the schedule looked like an unlimited one.
4. **The extension popup showed error codes** such as `confirm_timeout`. It now says in words why the browser kept a download; LinkGrabber does the same.
5. **Without the desktop app, the capture switch of the popup was on** and answered "Downloads are captured." It is now off and locked, like the other capture controls. When the background page cannot do something, the popup says so instead of reporting a success.
6. The input of the command palette had no focus ring.
7. The Drop Basket followed the theme of the system, not the theme chosen in the app.
8. The web view received the fields of a receipt that is not valid, although it did not show them. It no longer does.
9. The corners of the 16 px icon were not completely transparent.

**Checks that were missing or too weak**

- Icons: corners, the safe area of the Web icon, and the choice of the tray icon.
- Notices inside the container image, the portable archives and the extension zips.
- Style sheets that load something with `//host` or `@import`.
- The Web manifest must name the maskable icon.
- `check-old-names.sh` treated a failed search as a clean one.
- Every event that the interface waits for must be sent by the Rust side.
- `speed::cause_schedule` failed once on `macos-15-intel`, because it read the saved size of a held download too early. It now counts at the server; a transfer that is not held fails the test.
- The desktop check of a receipt and `downdeck receipt verify` are compared on valid, edited, foreign and mismatched input.

**Documents corrected:** the image limits in ADR-040 and the roadmap, the socket and token paths, the place of the file name in the add dialog, and the options of `verify-receipt`.

## 8. Verification of the change

`openspec validate --all --strict`: 39 of 39. `openspec-verify-change` was done by three separate review agents, which got the task without the conclusions of the author. Two compared all ten delta specs (25 requirements, 49 scenarios), the tasks and the design with the code at `d5a52a4`. The third checked the fixes.

| Review | CRITICAL | WARNING | SUGGESTION |
| :--- | ---: | ---: | ---: |
| Brand, CI, container, signature, terminal | 0 | 4 | 9 |
| Desktop, Web UI, extension | 2 | 5 | 11 |
| The fixes themselves | 0 | 3 | 4 |
| **Fixed** | **2 of 2** | **12 of 12** | **17 of 24** |

| Dimension | Status |
| :--- | :--- |
| Completeness | 30 of 31 tasks at the time of the review; the last one, the archive, followed the sign-off. 25 of 25 requirements are implemented. |
| Correctness | 49 of 49 scenarios have a test, a gate or, for the real window, the check in §5 |
| Coherence | `design.md` is followed. No standing rule of the plan is broken. |

The seven open suggestions:

1. CI compares the names of crates, not their versions.
2. The Web test at 390 px opens the main pages, not every dialog.
3. No test presses the space key on the switch of the extension.
4. The search in the settings does not know every word of a field.
5. A stream is recognised by the ending of its address.
6. `FORBIDDEN_MANIFEST_CRATES` of the desktop gate does not list the signature crates.
7. `F1` does nothing while another dialog is open, and closing the first-steps card leaves the focus on the page.

## 9. Known limits and hardware that nobody has looked at

**Not looked at. The code compiles and its tests pass in CI, nothing more is claimed:**

- **macOS:** the window in WKWebView, the template icon in the menu bar on light and dark, the notarisation prompt.
- **Linux:** the window in WebKitGTK, the tray icon in GNOME, KDE and others, Wayland.
- **Windows on ARM**, more than one monitor, and scaling other than 100 %.
- **Installers:** none was installed before the sign-off. The contents were opened, and the programs of the portable archive were started. Since then the Windows `.exe` was installed, see §10; the `.msi` and the packages for macOS and Linux were not.
- **Screen readers:** names and roles were read from the accessibility tree, not heard.
- **Phones:** the Web UI was tested at 390 px in a desktop browser. It was not installed on an Android phone.

**Open for the owner before the first tag**

- The repository is still named `easy-download`. All pinned links name `downdeck` already, so the update check and the package files fail until it is renamed.
- `DOWNDECK_MINISIGN_PUBKEY` and the production key are not set. Without them, a release has no minisign signature.
- Installers are not signed by Apple or Microsoft.

**Behaviour**

- The Windows `.exe` installer does not stop a running daemon (§10). Uninstalling then leaves `downdeck-daemon.exe` behind, and an update keeps the old one.
- A paused download that is resumed while no place is free is still shown as "Paused", not as "Queued" (daemon, older than Phase 8).
- `F1` does nothing while another dialog is open.
- After the first-steps card is closed, the focus goes to the page, not to a control.
- The search in the settings finds titles and descriptions, not every word of a field.
- "Download a stream" in the add dialog recognises addresses that end in `.m3u8` or `.mpd`.

**Checks**

- The notices inside the installers were looked up by hand for §3. CI checks the portable archives for Windows, the extension zips, the image and the files of the Web UI.
- The memory of a list with 50,000 downloads was not measured again since Phase 2.
- CI compares the names of crates, not their versions; the unchanged lock files cover the versions.

## 10. After the archive: programs and data shared one folder

The first real installation on Windows, after the sign-off, showed a defect of the rename in Milestone 8.1. The `.exe` installer puts the programs into `%LOCALAPPDATA%\Downdeck`, and the daemon kept its data in `%LOCALAPPDATA%\downdeck`. Windows ignores the case of names, so both were one folder. Under the former product name the two names were different.

**Fix:** on Windows the data is now in `%LOCALAPPDATA%\downdeck-data`. `ui-state.json` moved there too; before, it was in the folder of the WebView2 profile, which the uninstaller can delete. macOS, Linux, portable mode and the installer template are unchanged. There was no release, so nothing is migrated.

Checked with a real installation (debug build of the fix, stock Tauri template, Windows 11):

| Step | Programs `Downdeck\` | Data `downdeck-data\` |
| :--- | :--- | :--- |
| Install | 3 programs, 2 licences, `uninstall.exe` | does not exist yet |
| Start, download a file, close, quit | unchanged, compared by SHA-256 | database, token while the daemon runs, `ui-state.json` |
| Uninstall, daemon stopped | gone | unchanged, compared by SHA-256 |
| Install again and start | as before | the download is still in the list |
| Uninstall with "Delete the application data" | gone, and the WebView2 profile too | unchanged, compared by SHA-256 |
| Uninstall while the daemon runs (after "Quit") | `downdeck-daemon.exe` stays | stays |
| Install another build while the daemon runs | the old `downdeck-daemon.exe` stays, exit code `0` | stays |

The last two rows are not caused by the folders. The stock template looks only for a running `downdeck-desktop.exe`. This is open.
