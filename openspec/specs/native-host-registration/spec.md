# native-host-registration Specification

## Purpose

Specify the only code path that writes Native Messaging registrations: `downdeck native-host install|uninstall|status` and the Desktop Settings panel, covering the verified per-user manifest/registry matrix for Chrome, Edge, Brave, Firefox, and Chromium on Windows, macOS, and Linux, Standard vs Portable isolation, a stable host copy, and honest sandbox diagnostics.

## Requirements

### Requirement: Registration Only By Explicit User Command
No installer step, first run, desktop launch, daemon start, or extension action SHALL write any Native Messaging manifest or registry value. Registration MUST happen only through `downdeck native-host install` or the labelled Desktop button, which MUST first print or show the exact planned writes and require `--yes` or a confirmation dialog; `--dry-run` MUST print the plan and write nothing.

#### Scenario: Normal operation writes nothing
- **WHEN** the desktop app, daemon, and CLI run in Standard and Portable modes without `native-host install`
- **THEN** a before/after snapshot of `HKCU\Software\*\NativeMessagingHosts`, `~/.config`, `~/.mozilla`, and `~/Library` MUST show zero changes attributable to the app

#### Scenario: Plan precedes writes
- **WHEN** `downdeck native-host install --browser chrome` runs without `--yes`
- **THEN** it MUST print every file and registry value it would create and exit without writing

### Requirement: Verified Per-User Target Matrix and Schema Split
The registrar SHALL write only per-user targets and MUST NOT write `HKLM`, system directories, or require elevation. Chromium-family manifests MUST use `allowed_origins` and Firefox manifests `allowed_extensions`, as separate documents. Targets are Chrome, Edge, Firefox, Chromium, and Brave on Windows (registry) and macOS/Linux (per-user directories), as listed in the design.

#### Scenario: Schema difference is enforced
- **WHEN** manifests are rendered for each browser
- **THEN** Chromium-family documents MUST contain `allowed_origins` and no `allowed_extensions`, and Firefox documents MUST contain `allowed_extensions` and no `allowed_origins`

#### Scenario: No elevation and no system scope
- **WHEN** `install --browser all` runs as a standard user
- **THEN** it MUST succeed without elevation and MUST NOT touch `HKLM`, `/etc`, `/usr`, or `/Library`

#### Scenario: Chromium family lists every store ID
- **WHEN** the Chromium manifest is rendered
- **THEN** `allowed_origins` MUST list each compiled-in Chromium-family extension ID (Chrome Web Store, Edge Add-ons) in the form `chrome-extension://<id>/` with no wildcards

#### Scenario: Windows registry keys
- **WHEN** `install` plans Windows targets
- **THEN** Chrome and Brave MUST use `HKCU\Software\Google\Chrome\NativeMessagingHosts\io.github.mfayize.downdeck.native_host`, Edge `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\…`, Firefox `HKCU\SOFTWARE\Mozilla\NativeMessagingHosts\…`, and Chromium `HKCU\Software\Chromium\NativeMessagingHosts\…`

### Requirement: Brave Placement Is Verified, Not Assumed
On macOS and Linux the registrar SHALL write Brave's registration to the locations established by the M3.4 empirical verification on real Brave, defaulting to Chrome's per-user directory plus Brave's own directory until that verification narrows it, and `status` MUST report which location Brave actually resolved.

#### Scenario: Brave contradiction is closed by test
- **WHEN** M3.4 completes
- **THEN** the repository MUST record, per OS, the Brave path that produced a working `connectNative` round trip, and the registrar MUST write only paths proven or explicitly marked unverified in `status`

### Requirement: Marker-Based Safe Uninstall and Foreign-Entry Protection
Every manifest SHALL carry the fixed description `Downdeck native messaging host (managed by downdeck; remove with: downdeck native-host uninstall)`. `uninstall` MUST remove only registry values and files bearing that marker whose `path` references a host it manages, MUST refuse entries with the same host name but another description (`foreign`) without an explicit `--force-replace`, and MUST NOT create hidden backups of other applications' entries.

#### Scenario: Foreign entry is preserved
- **WHEN** a registry value or manifest named `io.github.mfayize.downdeck.native_host` exists with a different description
- **THEN** `uninstall` MUST leave it untouched and `status` MUST report `foreign`

#### Scenario: Install then uninstall is clean
- **WHEN** `install --yes` then `uninstall --yes` run on a clean profile
- **THEN** the filesystem and registry MUST return to their prior state

### Requirement: Stable Host Copy and Portable Isolation
In Standard mode `install` SHALL copy the bundled host to a stable per-user directory and register that path. In Portable mode it SHALL register `<portable-root>/downdeck-native-host[.exe]` beside `.portable`, and the host MUST derive portable mode from its own executable directory with no arguments. One registration slot exists per browser, and replacing the active target MUST require explicit confirmation.

#### Scenario: Standard registration survives an AppImage remount
- **WHEN** the desktop app is an AppImage whose mount path changes between runs
- **THEN** the registered host path MUST still resolve

#### Scenario: Portable registration discloses its single outside write
- **WHEN** `install --portable E:\downdeck` runs on Windows
- **THEN** the plan MUST list the manifest files inside `E:\downdeck\data\native-host\` and exactly the registry values outside it

#### Scenario: Switching targets is explicit
- **WHEN** the active registration points at a different root than the requested one
- **THEN** the command MUST name the current and new target and require confirmation before replacing

#### Scenario: Missing portable drive is reported
- **WHEN** the registered root no longer exists
- **THEN** `status` MUST report `stale` and the extension MUST fail open

#### Scenario: Windows portable manifests stay inside the root
- **WHEN** a portable install runs on Windows
- **THEN** manifest JSON files MUST be written under the portable root so the registry value is the only outside write

### Requirement: Caller Allowlist Integrity in Registration
Release builds SHALL register only extension IDs present in the compiled-in allowlist; `--extension-id` MUST be accepted only in builds with feature `dev-extension-ids` (or `debug_assertions`) and MUST be rejected in release builds unless the value equals a compiled-in ID. `downdeck-native-host.json` MUST be written with mode `0600` in a user-owned directory (Unix), contain only a canonical absolute `daemon_exe` path, and be `<= 4 KiB`.

#### Scenario: Release build refuses an arbitrary ID
- **WHEN** a release `downdeck` runs `native-host install --extension-id aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa`
- **THEN** it MUST refuse with an explanatory error and write nothing

### Requirement: Sandbox and Unsupported-Browser Diagnostics
`status` SHALL detect likely sandboxed or unsupported installs (Snap: `~/snap/<browser>`; Flatpak: `~/.var/app/<id>`) and report `unsupported-sandbox` with guidance instead of writing a manifest that cannot work, and MUST NOT ship `flatpak-spawn` wrapper scripts. Tier C browsers (Chromium, Vivaldi, Opera, Zen, LibreWolf, Waterfox) SHALL be reachable only through `--manifest-dir` and labelled best-effort.

#### Scenario: Snap Firefox is not silently mis-registered
- **WHEN** `~/snap/firefox` exists and `install --browser firefox` runs
- **THEN** the command MUST report the sandbox limitation and write no manifest unless `--manifest-dir` is given

### Requirement: Desktop Integration Through Explicit Commands
The Desktop Settings panel SHALL expose exactly four new commands, `native_host_status`, `native_host_install_plan`, `native_host_install`, and `native_host_uninstall`, each in the Tauri ACL allow-list, with confirmation dialogs opened from Rust; the WebView MUST receive only display strings from the plan and MUST NOT be able to name paths or registry keys.

#### Scenario: WebView cannot choose targets
- **WHEN** a command argument contains a path, registry key, or unknown browser name
- **THEN** it MUST be rejected by `deny_unknown_fields` validation before any plan is computed

#### Scenario: Gate script knows the new surface
- **WHEN** `check-tauri-security.mjs` runs on the updated desktop app
- **THEN** it MUST pass with `externalBin == ["binaries/downdeck-daemon","binaries/downdeck-native-host"]` and the four commands granted, and fail on fixtures that add a different `externalBin`, a missing/extra command, or any of `dm-core`, `dm-db`, `dm-net`, `dm-storage` in the desktop graph

### Requirement: Windows Registry Access Isolated in dm-platform
Registry reads/writes/deletes SHALL be implemented as a small safe wrapper in `dm-platform` (with a `// SAFETY:` per unsafe block and one added `windows-sys` feature `Win32_System_Registry`), MUST target `HKCU` only, and MUST add no new third-party crate.

#### Scenario: Round trip under a unique test key
- **WHEN** the registry test writes, reads back, and deletes `…\NativeMessagingHosts\io.github.mfayize.downdeck.native_host.test.<uuid>`
- **THEN** it MUST observe the value and leave no residue

#### Scenario: Dependency discipline
- **WHEN** `cargo tree` and `Cargo.lock` are compared before and after the change
- **THEN** no new third-party crate MUST appear
