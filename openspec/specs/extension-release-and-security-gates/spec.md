# extension-release-and-security-gates Specification

## Purpose

Define the extension's pinned build stack, strict CSP, reproducible artifacts, the static security gate `check-extension-security.mjs` (rules R-1..R-14 with negative fixtures), token parity with the desktop app, CI jobs, store/AMO packaging, and the host/desktop release-gate updates.

## Requirements

### Requirement: Pinned, Script-Free, Decoupled Build
`apps/extension` SHALL use exact-pinned WXT `0.21.5`, Svelte `5.61.1`, Vite `8.4.4`, and TypeScript `~6.0.3` with a committed lockfile, `engines {node ">=22.12", npm ">=10.9"}`, and only `npm ci --ignore-scripts`. It MUST NOT couple to `apps/desktop`, use `webextension-polyfill`, `@types/chrome`, or `@tauri-apps/*`, and every Firefox build MUST pass `--mv3`.

#### Scenario: Install and build without lifecycle scripts
- **WHEN** CI runs `npm ci --ignore-scripts` then builds Chromium and Firefox
- **THEN** both builds MUST succeed and `npm audit --audit-level=high` MUST exit `0`

#### Scenario: Firefox cannot silently fall back to MV2
- **WHEN** a build script omits `--mv3` for Firefox
- **THEN** the security gate MUST fail with rule R-1

#### Scenario: Exact pins and no forbidden packages
- **WHEN** `package.json` is checked
- **THEN** every dependency version MUST be exact (no `^`/`~` except `typescript ~6.0.3`) and none of the forbidden packages MUST be present

### Requirement: Strict Extension CSP and No Remote Code or Network
The extension-pages CSP SHALL be exactly `default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'` (dropping `style-src-attr` if unused). The extension MUST NOT call `fetch`, `XMLHttpRequest`, or `WebSocket`, load remote scripts/fonts/CDNs, or include telemetry.

#### Scenario: Weakened CSP fails the gate
- **WHEN** a build adds `unsafe-eval`, `unsafe-inline` outside `style-src-attr`, `data:`/`blob:` in script, a remote origin, or `wasm-unsafe-eval`
- **THEN** rule R-4 MUST fail

#### Scenario: Network APIs are absent
- **WHEN** the source contains `fetch(`, `XMLHttpRequest`, or `WebSocket`
- **THEN** rule R-6 MUST fail

### Requirement: Manifest Gate Rules R-1 Through R-5
`scripts/check-extension-security.mjs` SHALL enforce on every built target: **R-1** `manifest_version == 3`; **R-2** the exact permission allow-list with `<all_urls>` only under `optional_host_permissions`; **R-3** no `content_scripts`, `externally_connectable`, `web_accessible_resources`, or required `host_permissions`; **R-4** the exact CSP; **R-5** `incognito == "not_allowed"`. Each rule MUST have negative fixtures.

#### Scenario: R-1 catches Firefox MV2
- **WHEN** a Firefox build has `manifest_version: 2`
- **THEN** the gate MUST exit non-zero naming R-1

#### Scenario: R-2 and R-3 catch widened access
- **WHEN** a fixture adds `tabs`, a required `<all_urls>`, a content script, or `web_accessible_resources`
- **THEN** the gate MUST fail naming R-2 or R-3

#### Scenario: R-5 catches incognito
- **WHEN** `incognito` is `spanning`, `split`, or absent
- **THEN** the gate MUST fail naming R-5

### Requirement: Source and Dependency Gate Rules R-6 Through R-9
The gate SHALL enforce **R-6** no dangerous source patterns (dynamic code, HTML sinks, `{@html`, `importScripts`, external messaging, network APIs, remote `http(s)://` literals outside an allowlist); **R-7** every `onMessage`/`onConnect` handler validates `sender.id`; **R-8** extension-derived and compiled host extension IDs match; **R-9** no install scripts, no non-registry lockfile resolutions, and top-level dependencies on an allow-list.

#### Scenario: R-6 catches dangerous sinks
- **WHEN** source contains `eval(`, `new Function`, `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, `{@html`, `importScripts`, `onMessageExternal`, `fetch(`, `XMLHttpRequest`, `WebSocket`, or a non-allowlisted remote URL literal
- **THEN** the gate MUST fail naming R-6 and the file

#### Scenario: R-7 catches unauthenticated handlers
- **WHEN** a message handler never references `sender.id`
- **THEN** the gate MUST fail naming R-7

#### Scenario: R-8 catches ID drift
- **WHEN** the dev key's derived ID differs from the dev constant in `crates/dm-native-host`
- **THEN** the gate MUST fail naming R-8

#### Scenario: R-9 catches supply-chain drift
- **WHEN** the lockfile contains a `git+`, `file:`, or `http:` resolution, a `postinstall` script, or an unlisted top-level package
- **THEN** the gate MUST fail naming R-9

### Requirement: Artifact Gate Rules R-10 Through R-14
The gate SHALL enforce **R-10** size budgets, **R-11** Firefox `gecko.id`, `strict_min_version: "140.0"`, `gecko_android.strict_min_version: "142.0"`, and `data_collection_permissions` present, **R-12** no `storage` write whose key matches `/cookie|authorization|token|secret/i`, **R-13** store-release zips contain no manifest `"key"`, and **R-14** the Firefox manifest contains no `minimum_chrome_version`.

#### Scenario: R-10 size budget
- **WHEN** an extension zip exceeds `250 KB` or popup JS exceeds `40 KB` gzip
- **THEN** the gate MUST fail naming R-10

#### Scenario: R-11 and R-12
- **WHEN** the Firefox manifest lacks the gecko ID or `data_collection_permissions`, or source writes a cookie-named storage key
- **THEN** the gate MUST fail naming R-11 or R-12

#### Scenario: R-13 dev key never ships
- **WHEN** a store-release zip contains a manifest `"key"`
- **THEN** the gate MUST fail naming R-13

#### Scenario: R-14 Firefox purity
- **WHEN** the Firefox manifest contains `minimum_chrome_version`
- **THEN** the gate MUST fail naming R-14

### Requirement: Dev Key and Extension IDs
A development public `"key"` MAY be injected only for unpacked development/CI builds (its private half MUST NOT be committed or retained), the Firefox gecko ID SHALL be `downdeck@mfayize.github.io`, and production Chrome Web Store/Edge IDs SHALL be committed constants in `crates/dm-native-host` updated when listings are created. Dev IDs MUST be compiled only under `cfg(any(debug_assertions, feature = "dev-extension-ids"))`.

#### Scenario: Release host contains no dev ID
- **WHEN** the production host binary is scanned
- **THEN** the dev extension ID string MUST be absent and CI MUST fail if it is present

#### Scenario: ID parity
- **WHEN** the dev key's derived ID is computed
- **THEN** it MUST equal the dev constant in the host (rule R-8)

### Requirement: Design Token Parity Without Coupling
The extension SHALL keep its own `src/styles/tokens.css` containing a subset of the `docs/design/MASTER.md` semantic variables, and CI SHALL fail if any shared variable name has a different value than `apps/desktop/src/styles/tokens.css`.

#### Scenario: Drift is caught
- **WHEN** an extension token value differs from the desktop value
- **THEN** `check-token-parity.mjs` MUST exit non-zero naming the token

### Requirement: Deterministic Artifacts and AMO Source Bundle
CI SHALL build `dist-chrome.zip` and `dist-firefox.zip` twice from clean checkouts and fail on any SHA-256 difference, and SHALL produce `sources-firefox.zip` with `git archive` plus a `BUILD.md` pinning Node/npm versions and exact commands. Extension zips MUST be `<= 250 KB` and popup JS `<= 40 KB` gzip.

#### Scenario: Reproducible builds
- **WHEN** the reproducibility job runs
- **THEN** both zips' hashes MUST be identical across the two builds

#### Scenario: Source bundle is deterministic
- **WHEN** `git archive` runs twice for the same commit
- **THEN** the archives MUST be byte-identical

#### Scenario: Size budget
- **WHEN** a build exceeds `250 KB`
- **THEN** rule R-10 MUST fail

### Requirement: CI Jobs and Host Gates
`ci.yml` SHALL gain `native-host-boundary` (6-target forbidden-crate assertions and `cargo tree -p dm-native-host` checks), `extension-ci` (check, lint, test, both builds, security gate, token parity, `web-ext lint`, audit), `extension-reproducibility`, and extension E2E jobs, and the existing fuzz job SHALL compile `fuzz_native_frame` and `fuzz_native_sanitize`. All third-party actions MUST be SHA-pinned with `permissions: contents: read`.

#### Scenario: New crate is covered by existing jobs
- **WHEN** `dm-native-host` is added
- **THEN** `Format & Clippy`, `MSRV`, and the six-platform `Test Matrix` MUST run its unit and integration tests

#### Scenario: Host release ID gate
- **WHEN** the release workflow builds `downdeck-native-host`
- **THEN** it MUST build without feature `dev-extension-ids` and assert the dev ID string is absent

### Requirement: Release Pipeline Integration and Size Gates
`release.yml` SHALL build `downdeck-native-host` with the `dist` profile for all six Tier-1 targets, bundle it as a Tauri `externalBin` and next to `.portable` in portable archives, publish `dist-chrome.zip`, `dist-firefox.zip`, `sources-firefox.zip`, and `SHA256SUMS`, attach SLSA provenance, and keep the installer size gate (`< 20,000,000 B`; AppImage `< 120,000,000 B`).

#### Scenario: Installers stay within budget
- **WHEN** the dry-run release completes on all six targets
- **THEN** every installer MUST remain below its gate and the measured growth MUST be recorded in `docs/benchmarks/phase-3-browser-baseline.md`

#### Scenario: Desktop gate script is updated
- **WHEN** `check-tauri-security.mjs` runs after the externalBin change
- **THEN** it MUST pass with the two sidecars and four `native_host_*` commands, with negative fixtures for any other `externalBin`, missing/extra command, and forbidden crates `dm-core`/`dm-db`/`dm-net`/`dm-storage`

### Requirement: Browser E2E and Manual Matrix
CI SHALL run Playwright Chromium E2E with the host registered inside the test profile directory, a Firefox E2E harness proven in the M3.4 spike (non-blocking until stable), and the repository SHALL keep a manual matrix checklist covering Chrome, Edge, Brave, and Firefox for register, round trip, Standard/Portable switch, uninstall, and no console flash.

#### Scenario: Core flows are exercised end to end
- **WHEN** the E2E suite runs
- **THEN** it MUST cover GET hand-off, POST and one-time-URL non-interception, daemon-offline fail-open with SHA-256 equality, Smart Refresh success and 409, and LinkGrabber batch completion

#### Scenario: Matrix cells are honest
- **WHEN** `docs/benchmarks/phase-3-browser-baseline.md` is reviewed
- **THEN** every browser/OS cell MUST read PASS, UNSUPPORTED with reason, or NOT MEASURED with reason

### Requirement: Declared Extension Icons
The manifest SHALL declare local PNG icons of `16`, `32`, `48` and `128` px in both `icons` and `action.default_icon`. They MUST add no permission and no web-accessible resource, and both packages MUST stay below their size limit.

#### Scenario: Icon missing from a package
- **WHEN** a declared icon is absent from the Chrome or Firefox package
- **THEN** the extension security check fails

#### Scenario: Icon exposed to pages
- **WHEN** an icon is listed as a web-accessible resource
- **THEN** the extension security check fails
