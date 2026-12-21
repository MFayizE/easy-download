# Phase 6 — Milestone 6.3 Supply-Chain Audit (`apps/web`)

**Date:** 2026-12-21 · **Scope:** `apps/web/package-lock.json` (npm, `lockfileVersion` 3, **249** registry-resolved packages: 14 direct + 235 transitive incl. the one optional macOS-only `fsevents`; lockfile SHA-256 first 16 hex `80f076b6920b0afb`) and `apps/web/e2e/package-lock.json` (3 packages: `@playwright/test 1.66.1`, `playwright`, `playwright-core`; SHA-256 first 16 hex `7f75286f4edf0ee8`) · **Auditor skill:** `trailofbits/skills` → `supply-chain-risk-auditor` (project scope, `skills-lock.json`).

## 1. Method (and its limits)

| Item | Detail |
| :--- | :--- |
| Tool | `scripts/collect.py` + `scripts/render.py` from the skill, run with the local Python (`uv` is not installed). Registry, advisory (OSV) and OpenSSF Scorecard metadata only; the collector installs and executes nothing. Reports below are verbatim except that local filesystem paths are redacted. |
| Direct vs transitive | Every criterion except advisories applies to direct dependencies only. The 234 registry-verified packages beyond the direct set were checked for known advisories at their locked versions and nothing else (stated by the tool). |
| Independent cross-check | `npm audit --audit-level=high` (npm 10.9) reports `found 0 vulnerabilities` for both lockfiles (§4). |
| Why two lockfiles | The shipped UI has **one** runtime dependency (`@tanstack/svelte-virtual 3.14.4`). The Playwright suite lives in its own package (`apps/web/e2e`) so that the browser-automation tree never enters the lockfile whose build output is embedded in the daemon. |

## 2. `apps/web` — collector report (verbatim)

## Supply Chain Risk Report — `web`

**Scanned:** `apps\web`  
**Manifests read:** `package.json`, `package-lock.json`  
**Scanned at:** 2026-12-21T14:41:21+00:00  
**Direct dependencies:** 14 (npm 14)

### Summary

- **No known advisory affects any of the 14 direct dependencies**, checked at the versions this project resolves.
- No known advisory affects any of the 234 registry-verified transitive packages at their locked versions.
- 1 of 14 dependencies carry at least one finding, 0 of which reach production.
- Weakest coverage: **Publisher concentration**, established for 4 of 14; the Coverage section lists every criterion.

### Production dependencies

1 dependency is declared as runtime dependencies and ship in the built artifact. Advisory status is given for every one, clean or not.

| Dependency | Version | Advisories | Other findings |
|---|---|---|---|
| `@tanstack/svelte-virtual` | 3.14.4 | none known | — |

### Findings

No dependency was flagged on these criteria.

### Upstream repository and CI hygiene — OpenSSF Scorecard

These criteria describe each dependency's own repository, not the audited
project. Remediation, where any exists, is upstream.

#### Build-time only

Declared as development dependencies. A compromise here reaches build and CI hosts rather than users of the shipped artifact.

| Dependency | Version | Weekly downloads | Findings |
|---|---|---|---|
| `vite` | 8.4.4 | 321,874,516/wk | Binary-Artifacts scores 1/10 (below 10) |

### Transitive advisories

No known advisory affects any of the 234 registry-verified packages beyond the direct set (resolved by `package-lock.json`), at the locked versions. Only advisories were checked at this depth; every other criterion in this report describes direct dependencies only.

### Informational

Measured, not flagged.

- **CI token permissions**: median 0/10 across 11 scored dependencies; 6 score below 6. Not flagged — this measures whether CI workflows declare least-privilege tokens, which tracks project maturity rather than the likelihood of malicious code being published.
- **Changes reviewed by a second person**: median 8/10 across 11 scored dependencies; 4 score below 6. Not flagged — this measures the share of recent commits reviewed by a second person, which is low for most small single-maintainer projects and largely restates publisher concentration.
- **Publish provenance**: 10 of 14 publish with build provenance.
  Without: `@eslint/js`, `eslint`, `globals`, `typescript`
- **Security policy published**: 11 of 14 publish a security policy.
  Without: `@tanstack/svelte-virtual`, `@testing-library/svelte`, `globals`
- **Download volume**: established for 14 of 14; median 179,385,766/week. Lowest: `@tanstack/svelte-virtual` (211,011/wk), `@testing-library/svelte` (1,562,097/wk), `eslint-plugin-svelte` (2,671,252/wk).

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
| Dangerous CI workflow | scorecard | 11/14 | 0 | 3 |
| CI token permissions | scorecard | 11/14 | 0 | 3 |
| Checked-in binaries | scorecard | 11/14 | 1 | 3 |
| Changes reviewed by a second person | scorecard | 11/14 | 0 | 3 |
| Publish provenance | info | 14/14 | 0 | 0 |
| Security policy published | info | 14/14 | 0 | 0 |
| Download volume | info | 14/14 | 0 | 0 |

### Not assessable

**Checked-in binaries**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

**Changes reviewed by a second person**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

**Dangerous CI workflow**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

**Publisher concentration**

- 10 dependencies — publishes from CI with provenance, so the effective publisher set is whoever can merge to the release branch — not externally observable: `@sveltejs/vite-plugin-svelte`, `@tanstack/svelte-virtual`, `@testing-library/svelte`, `eslint-plugin-svelte`, `jsdom`, `svelte` and 4 more

**CI token permissions**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

### Method and caveats

- cache directory ownership was not verified: os.getuid is POSIX-only, so a cache at <user temp>\supply-chain-risk-auditor-cache owned by another user would not be detected on this platform. Keep the cache under your own user profile, or pass --cache with a private path.
- Repository-level criteria (archived, maintenance activity, security policy, and the Scorecard checks) describe the source repository rather than the package. 14 dependencies resolve to 13 distinct repositories, so one repository can appear as several findings. Shared: github.com/eslint/eslint
- Optional tooling detected: npm. Not installed, so not used: bundler-audit, cargo-audit, osv-scanner, pip-audit.
- Every criterion except advisories applies to direct dependencies only. The 234 registry-verified packages resolved by package-lock.json were checked for known advisories at their locked versions, and for nothing else.
- HTTP sources: 60 fetched, 23 served from cache (oldest 0.0h old), 96 refetched as stale, 0 unavailable offline, 0 errors.


## 3. `apps/web/e2e` — collector report (verbatim)

## Supply Chain Risk Report — `e2e`

**Scanned:** `apps\web\e2e`  
**Manifests read:** `package.json`, `package-lock.json`  
**Scanned at:** 2026-12-21T14:41:31+00:00  
**Direct dependencies:** 1 (npm 1)

### Summary

- **No known advisory affects any of the 1 direct dependencies**, checked at the versions this project resolves.
- No known advisory affects any of the 2 registry-verified transitive packages at their locked versions.
- 1 of 1 dependencies carry at least one finding, 0 of which reach production.
- Weakest coverage: **Publisher concentration**, established for 0 of 1; the Coverage section lists every criterion.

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
| `@playwright/test` | 1.66.1 | 131,766,265/wk | Binary-Artifacts scores 6/10 (below 10) |

### Transitive advisories

No known advisory affects any of the 2 registry-verified packages beyond the direct set (resolved by `package-lock.json`), at the locked versions. Only advisories were checked at this depth; every other criterion in this report describes direct dependencies only.

### Informational

Measured, not flagged.

- **CI token permissions**: median 0/10 across 1 scored dependencies; 1 score below 6. Not flagged — this measures whether CI workflows declare least-privilege tokens, which tracks project maturity rather than the likelihood of malicious code being published.
- **Changes reviewed by a second person**: median 9/10 across 1 scored dependencies; 0 score below 6. Not flagged — this measures the share of recent commits reviewed by a second person, which is low for most small single-maintainer projects and largely restates publisher concentration.
- **Publish provenance**: 1 of 1 publish with build provenance.
- **Security policy published**: 1 of 1 publish a security policy.
- **Download volume**: established for 1 of 1; median 131,766,265/week. Lowest: `@playwright/test` (131,766,265/wk).

### Coverage

What was and was not measured, per criterion.

| Criterion | Tier | Assessed | Flagged | Not assessable |
|---|---|---|---|---|
| Known advisories | A | 1/1 | 0 | 0 |
| Deprecated or yanked | A | 1/1 | 0 | 0 |
| Repository archived | A | 1/1 | 0 | 0 |
| Maintenance activity | A | 1/1 | 0 | 0 |
| Publisher concentration | B | 0/1 | 0 | 1 |
| Install-time script execution | B | 1/1 | 0 | 0 |
| Dangerous CI workflow | scorecard | 1/1 | 0 | 0 |
| CI token permissions | scorecard | 1/1 | 0 | 0 |
| Checked-in binaries | scorecard | 1/1 | 1 | 0 |
| Changes reviewed by a second person | scorecard | 1/1 | 0 | 0 |
| Publish provenance | info | 1/1 | 0 | 0 |
| Security policy published | info | 1/1 | 0 | 0 |
| Download volume | info | 1/1 | 0 | 0 |

### Not assessable

**Publisher concentration**

- 1 dependency — publishes from CI with provenance, so the effective publisher set is whoever can merge to the release branch — not externally observable: `@playwright/test`

### Method and caveats

- cache directory ownership was not verified: os.getuid is POSIX-only, so a cache at <user temp>\supply-chain-risk-auditor-cache owned by another user would not be detected on this platform. Keep the cache under your own user profile, or pass --cache with a private path.
- Optional tooling detected: npm. Not installed, so not used: bundler-audit, cargo-audit, osv-scanner, pip-audit.
- Every criterion except advisories applies to direct dependencies only. The 2 registry-verified packages resolved by package-lock.json were checked for known advisories at their locked versions, and for nothing else.
- HTTP sources: 7 fetched, 1 served from cache (oldest 0.0h old), 0 refetched as stale, 0 unavailable offline, 0 errors.


## 4. Cross-checks and gates

- **`npm audit --audit-level=high`:** `found 0 vulnerabilities` (`apps/web` and `apps/web/e2e`); the same command is a CI gate (`web-ci`).
- **Install-time scripts:** exactly one package in the `apps/web` lockfile carries an install script — `node_modules/fsevents` (macOS-only optional file watcher, a transitive dependency of the Vite toolchain). `npm ci --ignore-scripts` is viable for the whole build (verified: install, `svelte-check`, `eslint`, `vitest`, `vite build` all succeed without running any lifecycle script). Rule `W-2` of `scripts/check-web-security.mjs` fails on any other install-script package or any `preinstall|install|postinstall|prepare|prepublish|prepack` script in `package.json`.
- **Registry-only, integrity-pinned:** `W-2` also requires every lockfile entry to resolve from `https://registry.npmjs.org/` with an `integrity` hash, and every direct dependency to be an exact pin (`typescript` `~6.0.3` is the single locked tilde range).
- **No Tauri:** `W-1` proves zero `@tauri-apps/*` in manifest, lockfile and sources.
- **Byte-reproducible build:** two clean builds of `apps/web` produce an identical SHA-256 over `dist/` (`scripts/hash-dist.mjs`; measured `7e22a0e1549a700d004de9df70901b9ada65e9f291b54b0b55a48cfa591e3476` on three consecutive builds, one after `rm -rf dist`); CI repeats the double build on every run.
- **Cargo:** Milestone 6.3 adds **zero** crates (`Cargo.lock` gains no `[[package]]` entry): asset embedding uses `include_bytes!` generated by `crates/dm-ipc/build.rs` (std only).

## 5. Findings and actions

| Finding | Datum | Action |
| :--- | :--- | :--- |
| `vite 8.4.4`: Scorecard *Checked-in binaries* `1/10` | The only flagged criterion across both trees; build-time only (does not reach the embedded artifact, which is plain JS/CSS/HTML/SVG). | None required. The built output is scanned by `check-web-security.mjs` and size-gated; no binary asset is embedded. |
| Publisher concentration unassessable for 10 of 14 | The affected packages publish from CI with provenance, so the effective publisher set is not externally observable. | None; reported as unassessable, not as risk. |
| Scorecard has no report for `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest` | Coverage gap of the upstream data source. | None. `@tanstack/svelte-virtual` is the single runtime dependency: `0` advisories, `211,011` weekly downloads, `3.14.4` exact-pinned, identical to the pin already shipped in the desktop UI. |
| No `--ignore-scripts` obstacle | Only `fsevents` (optional, macOS) declares an install script. | Keep `npm ci --ignore-scripts` in every CI job (already enforced). |
