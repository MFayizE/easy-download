# Phase 3 — Milestone 3.1 Supply-Chain Audit (`apps/extension`)

**Date:** 2026-12-20 · **Scope:** `apps/extension/package-lock.json` (npm, `lockfileVersion` 3, **545** registry-resolved packages: 14 direct + 531 transitive; 519 installed on Windows/Node 22, the other 26 are optional per-platform binaries) and the Rust side of this milestone (`Cargo.lock` / `fuzz/Cargo.lock`) · **Auditor skill:** `trailofbits/skills` → `supply-chain-risk-auditor` (project scope, `skills-lock.json`) · **Lockfile SHA-256 (first 16 hex):** `7c4277ba1b5706f2`.

> **Deferred:** `@playwright/test 1.66.1` (design §10.2) is **not** in this lockfile. It arrives with the Chromium E2E suite in Milestone 3.3 and will be audited then; this document covers the tree as committed in M3.1, which **does** include `web-ext 10.10.0`.

## 1. Method (and its limits)

| Item | Detail |
| :--- | :--- |
| Tool | `scripts/collect.py` + `scripts/render.py` from the skill, run with the local Python (`uv` is not installed). Registry, advisory (OSV) and OpenSSF Scorecard metadata only; the collector installs and executes nothing. |
| Authentication | `gh` was authenticated, so repository-level criteria were queried (the report below records 4 repositories without a Scorecard report). |
| Direct vs transitive | Every criterion except advisories applies to the 14 direct dependencies only. The 508 registry-verified packages beyond the direct set were checked for **known advisories at locked versions** and nothing else (stated by the tool, reproduced verbatim). |
| Independent cross-check | `npm audit` (npm 10.9.11) on the same lockfile, §4. |
| Cargo | Milestone 3.1 added **zero** third-party crates: the root `Cargo.lock` diff adds only the workspace package `dm-native-host`; `fuzz/Cargo.lock` gains only crates already locked in the root lockfile (`tungstenite`, `rand`, `sha1`, `zerocopy`, …, all via `dm-ipc`) plus the two workspace crates. Advisory status of the Rust tree is enforced by the existing CI `cargo-deny` job (`advisories licenses bans sources`). |

## 2. npm — collector report (verbatim)

#### Supply Chain Risk Report — `extension`

**Scanned:** `apps\extension`  
**Manifests read:** `package.json`, `package-lock.json`  
**Scanned at:** 2026-12-20T05:59:00+00:00  
**Direct dependencies:** 14 (npm 14)

### Summary

- **No known advisory affects any of the 14 direct dependencies**, checked at the versions this project resolves.
- **2 transitive packages carry known advisories** at the locked versions — see Transitive advisories.
- 1 of 14 dependencies carry at least one finding, 0 of which reach production.
- Weakest coverage: **Publisher concentration**, established for 4 of 14; the Coverage section lists every criterion.

### Production dependencies

Every direct dependency is declared as a development dependency, so none
of them ships in the built artifact.

### Findings

No dependency was flagged on these criteria.

### Upstream repository and CI hygiene — OpenSSF Scorecard

These criteria describe each dependency's own repository, not the audited
project. Remediation, where any exists, is upstream.

#### Build-time only

Declared as development dependencies. A compromise here reaches build and CI hosts rather than users of the shipped artifact.

| Dependency | Version | Weekly downloads | Findings |
|---|---|---|---|
| `vite` | 8.4.4 | 322,824,744/wk | Binary-Artifacts scores 1/10 (below 10) |

### Transitive advisories

2 packages of the 508 registry-verified packages beyond the direct set (resolved by `package-lock.json`) carry known advisories at the locked versions. Only advisories were checked at this depth.

| Package | Version | Reaches | Advisories |
|---|---|---|---|
| `css-what` (npm) | 6.2.2 | build-time only | GHSA-2xp8-p559-r942, GHSA-4x64-245j-54h4, GHSA-9j36-46c5-8qff |
| `minimatch` (npm) | 10.2.6 | build-time only | GHSA-c859-jr93-m5j4, GHSA-g3hv-75wg-m249 |

### Informational

Measured, not flagged.

- **CI token permissions**: median 0/10 across 10 scored dependencies; 6 score below 6. Not flagged — this measures whether CI workflows declare least-privilege tokens, which tracks project maturity rather than the likelihood of malicious code being published.
- **Changes reviewed by a second person**: median 8/10 across 10 scored dependencies; 2 score below 6. Not flagged — this measures the share of recent commits reviewed by a second person, which is low for most small single-maintainer projects and largely restates publisher concentration.
- **Publish provenance**: 10 of 14 publish with build provenance.
  Without: `@eslint/js`, `eslint`, `globals`, `typescript`
- **Security policy published**: 13 of 14 publish a security policy.
  Without: `globals`
- **Download volume**: established for 14 of 14; median 129,556,423/week. Lowest: `@wxt-dev/module-svelte` (17,719/wk), `web-ext` (744,989/wk), `wxt` (1,456,897/wk).

### Coverage

What was and was not measured, per criterion.

| Criterion | Tier | Assessed | Flagged | Not assessable |
|---|---|---|---|---|
| Known advisories | A | 14/14 | 0 | 0 |
| Deprecated or yanked | A | 14/14 | 0 | 0 |
| Repository archived | A | 14/14 | 0 | 0 |
| Maintenance activity | A | 14/14 | 0 | 0 |
| Publisher concentration | B | 4/14 | 0 | 10 |
| Install-time script execution | B | 14/14 | 0 | 0 |
| Dangerous CI workflow | scorecard | 10/14 | 0 | 4 |
| CI token permissions | scorecard | 10/14 | 0 | 4 |
| Checked-in binaries | scorecard | 10/14 | 1 | 4 |
| Changes reviewed by a second person | scorecard | 10/14 | 0 | 4 |
| Publish provenance | info | 14/14 | 0 | 0 |
| Security policy published | info | 14/14 | 0 | 0 |
| Download volume | info | 14/14 | 0 | 0 |

### Not assessable

**Checked-in binaries**

- 4 dependencies — OpenSSF Scorecard has no report for this repository: `@wxt-dev/module-svelte`, `eslint-plugin-svelte`, `vitest`, `wxt`

**Changes reviewed by a second person**

- 4 dependencies — OpenSSF Scorecard has no report for this repository: `@wxt-dev/module-svelte`, `eslint-plugin-svelte`, `vitest`, `wxt`

**Dangerous CI workflow**

- 4 dependencies — OpenSSF Scorecard has no report for this repository: `@wxt-dev/module-svelte`, `eslint-plugin-svelte`, `vitest`, `wxt`

**Publisher concentration**

- 10 dependencies — publishes from CI with provenance, so the effective publisher set is whoever can merge to the release branch — not externally observable: `@sveltejs/vite-plugin-svelte`, `@wxt-dev/module-svelte`, `eslint-plugin-svelte`, `svelte`, `svelte-check`, `typescript-eslint` and 4 more

**CI token permissions**

- 4 dependencies — OpenSSF Scorecard has no report for this repository: `@wxt-dev/module-svelte`, `eslint-plugin-svelte`, `vitest`, `wxt`

### Method and caveats

- cache directory ownership was not verified: os.getuid is POSIX-only, so a cache at <TEMP>\supply-chain-risk-auditor-cache owned by another user would not be detected on this platform. Keep the cache under your own user profile, or pass --cache with a private path.
- Repository-level criteria (archived, maintenance activity, security policy, and the Scorecard checks) describe the source repository rather than the package. 14 dependencies resolve to 12 distinct repositories, so one repository can appear as several findings. Shared: github.com/eslint/eslint, github.com/wxt-dev/wxt
- Optional tooling detected: npm. Not installed, so not used: bundler-audit, cargo-audit, osv-scanner, pip-audit.
- Every criterion except advisories applies to direct dependencies only. The 508 registry-verified packages resolved by package-lock.json were checked for known advisories at their locked versions, and for nothing else.
- HTTP sources: 8 fetched, 103 served from cache (oldest 4.8h old), 0 refetched as stale, 0 unavailable offline, 0 errors.

## 3. Judgment (not measured by the collector)

### 3.1 What to act on first
Nothing blocks the milestone. No direct dependency has an advisory, nothing ships in production dependencies (`npm ls --omit=dev` is empty: the only third-party code in a release zip is the Svelte runtime that Vite inlines into `chunks/legacy-*.js`), and the only transitive advisories sit behind `web-ext`, a CI/lint tool that never ships.

### 3.2 Transitive advisories (justification per finding)

| Package (locked) | Advisories | Severity | Reached via | Shipped? | Disposition |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `css-what 6.2.2` | GHSA-2xp8-p559-r942, GHSA-4x64-245j-54h4, GHSA-9j36-46c5-8qff (call-stack exhaustion on deeply nested selectors; selector-delimiter re-emission) | moderate | `web-ext → addons-linter → cheerio → cheerio-select / css-select` | **No** (dev/CI-only) | **Accepted.** `web-ext lint` parses only this repository's own built HTML/CSS under CI control; a crafted selector can at worst crash the linter (denial of service of a CI step, no code execution, no data path). The `wxt → linkedom → css-select` branch resolves `css-what 8.1.0`, which is outside the vulnerable range. |
| `minimatch 10.2.6` | GHSA-c859-jr93-m5j4, GHSA-g3hv-75wg-m249 (`escape()` mismatch; globparts amplification DoS) | moderate | `web-ext → multimatch` | **No** (dev/CI-only) | **Accepted.** Patterns are fixed in `web-ext`'s own code; input is this repo's file list. All other `minimatch` copies (`11.0.19`, `3.1.5`) are outside the vulnerable ranges. |

The only fix `npm audit` offers is `npm audit fix --force`, which would **downgrade** `web-ext` to 10.8.0 (a breaking change away from the latest release) to reach those versions; that trades a known-accepted DoS in a lint tool for an older linter. The CI gate therefore uses `npm audit --audit-level=high` (currently exit `0`: 0 high, 0 critical) so any **high/critical** advisory — direct or transitive — fails the build, and moderate advisories stay visible in the log. Re-evaluate when `web-ext` publishes a release that moves `cheerio`/`multimatch`.

### 3.3 Licenses (from `package-lock.json`, 545 packages)

| License | Packages | Note |
| :--- | ---: | :--- |
| MIT | 407 | |
| Apache-2.0 | 34 | |
| BSD-2-Clause | 32 | |
| ISC | 31 | |
| **MPL-2.0** | **18** | `web-ext`, `addons-linter`, `addons-moz-compare`, `addons-scanner-utils`, `eslint-plugin-no-unsanitized`, `fx-runner` and `lightningcss` (+ its 11 per-platform binaries). **All are `dev: true`; none is bundled into an extension zip.** MPL-2.0 is file-level copyleft and imposes no obligation on tooling that is only executed, so it is acceptable here. (`webextension-polyfill`, which *would* ship MPL-2.0 code, is deliberately not used and is gate-banned by R-9.) |
| BSD-3-Clause | 8 | |
| BlueOak-1.0.0 | 6 | permissive (`minimatch 11`, `graceful-fs`, `sax`, `isexe`, …) |
| CC0-1.0 | 2 | data packages (`@mdn/browser-compat-data`, `mdn-data`), dev only |
| Dual / compound | 6 | `jszip` (`MIT OR GPL-3.0-or-later`) → used under **MIT**; `node-forge` (`BSD-3-Clause OR GPL-2.0`) → used under **BSD-3-Clause**; `pako` (`MIT AND Zlib`), `type-fest` (`MIT OR CC0-1.0`), plus one `BSD-2-Clause OR MIT OR Apache-2.0` — all permissive; all dev only |
| Python-2.0 (`argparse 2.0.1`), BSD (`winreg 0.0.12`) | 2 | permissive; dev only |

No package carries an unlicensed, proprietary or GPL-only (without a permissive alternative) licence.

### 3.4 Install scripts
* `package.json` defines no `install`/`preinstall`/`postinstall` script (gate rule **R-9**).
* The collector's *Install-time script execution* criterion: 14/14 assessed, 0 flagged.
* The lockfile contains exactly one package with `hasInstallScript`: the **optional** macOS watcher `node_modules/fsevents`. R-9 fails on any other `hasInstallScript` entry. It is not installed on Windows/Linux and would not run under `--ignore-scripts`.
* All 545 lockfile entries resolve from `https://registry.npmjs.org/` (no `git+`, `file:`, `http:`, link or tarball-URL resolutions; enforced by R-9).
* Therefore `npm ci --ignore-scripts` is fully viable: §5.

### 3.5 Upstream-hygiene and coverage notes
* `vite 8.4.4` — Scorecard *Binary-Artifacts* 1/10 (identical to the Phase 2 desktop finding; fixtures in the upstream repo, build-time only, unchanged remediation: none available downstream).
* 4 direct dependencies have no Scorecard report (`@wxt-dev/module-svelte`, `eslint-plugin-svelte`, `vitest`, `wxt`); that is *unassessable*, not a finding. `wxt` and `@wxt-dev/module-svelte` come from the same upstream repository; the low-download figure for `@wxt-dev/module-svelte` (17,719/wk) and single effective maintainer of WXT are the known bus-factor risks recorded in design §10.2. Mitigations: exact pins, committed lockfile, `--ignore-scripts`, build-time-only reach, the R-1..R-14 gate on the produced manifests/zips, and byte-reproducible zips (CI job `extension-reproducibility`).
* `typescript` is pinned `~6.0.3` (not 7.x) because `typescript-eslint 8.76.0` peers `<6.1.0` (same as desktop).
* Deprecation notices printed by npm (transitive, not direct): `eslint@9.39.4` (bundled by `addons-linter`, used only by `web-ext lint`), `whatwg-encoding@3.1.1` (via `addons-linter → cheerio → encoding-sniffer`). Both dev/CI-only.
* Engines: `hookified@3.3.0`/`hashery@3.0.6` (reached from `eslint → file-entry-cache → flat-cache → cacheable`, i.e. also present in the desktop tree) declare `node >=22.18`; the repo floor is `>=22.12`. On Node 22.17 npm prints `EBADENGINE` warnings but installs and runs correctly; CI uses the current Node 22 release.
* `web-ext lint` on the Firefox build reports **0 errors, 0 notices, 1 warning**: `UNSAFE_VAR_ASSIGNMENT` at `chunks/legacy-*.js` — Svelte's compiled-template runtime assigns static, compile-time HTML (never dynamic data) to a `<template>`'s `innerHTML`, with Trusted Types support (`createHTML`). It is not our code; gate R-6 forbids `innerHTML`/`{@html}` in all extension sources.

## 4. `npm audit` (verbatim)

```text
$ npm audit
# npm audit report

css-what  2.0.0 - 8.0.0
Severity: moderate
css-what accepts and re-emits raw CSS structural delimiters in selectors (scope-escape / CSS injection in consumers) - https://github.com/advisories/GHSA-4x64-245j-54h4
css-what: Deeply nested selectors overflow the parser call stack - https://github.com/advisories/GHSA-2xp8-p559-r942
css-what: Serializing deeply nested selector ASTs exhausts the call stack - https://github.com/advisories/GHSA-9j36-46c5-8qff
fix available via `npm audit fix --force`
Will install web-ext@10.8.0, which is a breaking change
node_modules/css-what
  cheerio-select  >=1.0.0
  Depends on vulnerable versions of css-select
  Depends on vulnerable versions of css-what
  node_modules/cheerio-select
    cheerio  >=1.0.0-rc.1
    Depends on vulnerable versions of cheerio-select
    node_modules/cheerio
      addons-linter  >=3.2.0
      Depends on vulnerable versions of cheerio
      node_modules/addons-linter
        web-ext  >=6.1.0
        Depends on vulnerable versions of addons-linter
        Depends on vulnerable versions of multimatch
        node_modules/web-ext
  css-select  2.1.0 - 6.0.0
  Depends on vulnerable versions of css-what
  node_modules/css-select

minimatch  7.0.0 - 11.0.7
Severity: moderate
minimatch has potential denial of service via globparts amplification - https://github.com/advisories/GHSA-g3hv-75wg-m249
minimatch: minimatch.escape() output matches more or less than the literal input - https://github.com/advisories/GHSA-c859-jr93-m5j4
fix available via `npm audit fix --force`
Will install web-ext@10.8.0, which is a breaking change
node_modules/multimatch/node_modules/minimatch
  multimatch  >=7.0.0
  Depends on vulnerable versions of minimatch
  node_modules/multimatch

8 moderate severity vulnerabilities

To address issues that do not require attention, run:
  npm audit fix

To address all issues (including breaking changes), run:
  npm audit fix --force
$ npm audit --audit-level=high ; echo $?
0
```

## 5. `npm ci --ignore-scripts` proof

```text
$ rm -rf node_modules && npm ci --ignore-scripts ; echo exit=$?
npm warn deprecated whatwg-encoding@3.1.1: Use @exodus/bytes instead for a more spec-conformant and faster implementation
npm warn deprecated eslint@9.39.4: This version is no longer supported. Please see https://eslint.org/version-support for other options.

added 519 packages, and audited 520 packages in 23s

164 packages are looking for funding
  run `npm fund` for details

8 moderate severity vulnerabilities

To address issues that do not require attention, run:
  npm audit fix

To address all issues (including breaking changes), run:
  npm audit fix --force

Run `npm audit` for details.
exit=0
```

After the install `node_modules/fsevents` does not exist (optional, platform-gated) and no lifecycle script ran. The full pipeline that follows (`check → lint → test → build:all → zip:all → security → tokens:parity → web-ext lint → double-build SHA-256`) is recorded in the Milestone 3.1 review bundle and is re-run on every PR by CI job `extension-ci`.

## 6. Milestone 3.3 Lockfile Delta (`devDependencies` for Testing & E2E)

Added four exact-pinned **development-only** dependencies (none ship inside `dist-chrome.zip` or `dist-firefox.zip`), installed with `npm install --save-dev --save-exact --ignore-scripts`:

| Package | Version | License | Role |
| :--- | :--- | :--- | :--- |
| `@playwright/test` | `1.66.1` | `Apache-2.0` | Chromium E2E test runner against real local unpacked extension + `downdeck-native-host` + `downdeck-daemon` |
| `@webext-core/fake-browser` | `2.0.2` | `MIT` | In-memory WebExtensions API mock for Vitest unit tests |
| `jsdom` | `29.1.1` | `MIT` | DOM environment for Svelte 5 popup/options accessibility unit tests |
| `@testing-library/svelte` | `5.4.2` | `MIT` | Component testing utilities for Svelte 5 |

**Verification:**
- Packages audited: **569** (`+49` transitive packages).
- Install scripts across the entire lockfile: **`["node_modules/fsevents@2.3.3"]`** only (optional macOS watcher; zero new install scripts).
- `npm audit --audit-level=high`: **exit `0`** (`0` high/critical vulnerabilities; the same `8` moderate transitive notices in `web-ext` dev tooling: `css-what` and `minimatch`).
- Local `EBADENGINE` notice: `hashery@3.0.6` and `hookified@3.3.0` declare `node >= 22.18` (local host is `v22.17.0`; CI runs Node `>= 22.20`).
- `ALLOWED_TOP_LEVEL_DEPS` in `apps/extension/scripts/check-extension-security.mjs` updated explicitly for these four packages.
