# Phase 2 — Milestone 2.1 Supply-Chain Audit

**Date:** 2026-12-19 · **Scope:** `apps/desktop/package-lock.json` (npm, 245 registry-verified transitive packages + 16 direct) and `apps/desktop/src-tauri/Cargo.lock` (450 packages: 446 registry, 4 path) · **Auditor skill:** `trailofbits/skills` → `supply-chain-risk-auditor` (project scope, `skills-lock.json`).

## 1. Method (and its limits)

| Ecosystem | Tool | Notes |
| :--- | :--- | :--- |
| npm | `supply-chain-risk-auditor` `scripts/collect.py` + `render.py` (stdlib-only; run with the local Python 3.11.0 because `uv` is not installed). Reads registry, advisory and OpenSSF Scorecard metadata only; installs/executes nothing. | Authenticated `gh` (account `MFayizE`) was available, so repository-level criteria were queried. Report reproduced **verbatim** in §2. |
| Cargo | The skill does **not** parse `Cargo.lock` (its report states: *"Not installed, so not used: bundler-audit, cargo-audit, osv-scanner, pip-audit"*). Substituted: OSV.dev batch API (`/v1/querybatch`, includes RustSec) over all 446 registry packages at locked versions; `cargo metadata --locked` for licenses; real CI `EmbarkStudios/cargo-deny-action` (`advisories licenses bans sources`). | `cargo-audit`/`cargo-deny` are not installed locally; the CI run is the authoritative `cargo-deny` result. |

## 2. npm — collector report (verbatim)

# Supply Chain Risk Report — `desktop`

**Scanned:** `apps\desktop`  
**Manifests read:** `package.json`, `package-lock.json`  
**Scanned at:** 2026-12-19T14:16:07+00:00  
**Direct dependencies:** 16 (npm 16)

## Summary

- **No known advisory affects any of the 16 direct dependencies**, checked at the versions this project resolves.
- No known advisory affects any of the 245 registry-verified transitive packages at their locked versions.
- 3 of 16 dependencies carry at least one finding, 1 of which reaches production.
- Weakest coverage: **Publisher concentration**, established for 4 of 16; the Coverage section lists every criterion.

## Production dependencies

2 dependencies are declared as runtime dependencies and ship in the built artifact. Advisory status is given for every one, clean or not.

| Dependency | Version | Advisories | Other findings |
|---|---|---|---|
| `@tanstack/svelte-virtual` | 3.14.4 | none known | — |
| `@tauri-apps/api` | 2.13.0 | none known | — |

## Findings

No dependency was flagged on these criteria.

## Upstream repository and CI hygiene — OpenSSF Scorecard

These criteria describe each dependency's own repository, not the audited
project. Remediation, where any exists, is upstream.

### Reaches production

| Dependency | Version | Weekly downloads | Findings |
|---|---|---|---|
| `@tauri-apps/api` | 2.13.0 | 5,409,479/wk | Binary-Artifacts scores 7/10 (below 10) |

### Build-time only

Declared as development dependencies. A compromise here reaches build and CI hosts rather than users of the shipped artifact.

| Dependency | Version | Weekly downloads | Findings |
|---|---|---|---|
| `@tauri-apps/cli` | 2.13.1 | 5,229,608/wk | Binary-Artifacts scores 7/10 (below 10) |
| `vite` | 8.4.4 | 322,824,744/wk | Binary-Artifacts scores 1/10 (below 10) |

## Transitive advisories

No known advisory affects any of the 245 registry-verified packages beyond the direct set (resolved by `package-lock.json`), at the locked versions. Only advisories were checked at this depth; every other criterion in this report describes direct dependencies only.

## Informational

Measured, not flagged.

- **CI token permissions**: median 0/10 across 13 scored dependencies; 8 score below 6. Not flagged — this measures whether CI workflows declare least-privilege tokens, which tracks project maturity rather than the likelihood of malicious code being published.
- **Changes reviewed by a second person**: median 8/10 across 13 scored dependencies; 4 score below 6. Not flagged — this measures the share of recent commits reviewed by a second person, which is low for most small single-maintainer projects and largely restates publisher concentration.
- **Publish provenance**: 12 of 16 publish with build provenance.
  Without: `@eslint/js`, `eslint`, `globals`, `typescript`
- **Security policy published**: 13 of 16 publish a security policy.
  Without: `@tanstack/svelte-virtual`, `@testing-library/svelte`, `globals`
- **Download volume**: established for 16 of 16; median 129,556,423/week. Lowest: `@tanstack/svelte-virtual` (211,765/wk), `@testing-library/svelte` (1,575,984/wk), `eslint-plugin-svelte` (2,678,384/wk).

## Coverage

What was and was not measured, per criterion.

| Criterion | Tier | Assessed | Flagged | Not assessable |
|---|---|---|---|---|
| Known advisories | A | 16/16 | 0 | 0 |
| Deprecated or yanked | A | 16/16 | 0 | 0 |
| Repository archived | A | 16/16 | 0 | 0 |
| Maintenance activity | A | 16/16 | 0 | 0 |
| Publisher concentration | B | 4/16 | 0 | 12 |
| Install-time script execution | B | 16/16 | 0 | 0 |
| Dangerous CI workflow | scorecard | 13/16 | 0 | 3 |
| CI token permissions | scorecard | 13/16 | 0 | 3 |
| Checked-in binaries | scorecard | 13/16 | 3 | 3 |
| Changes reviewed by a second person | scorecard | 13/16 | 0 | 3 |
| Publish provenance | info | 16/16 | 0 | 0 |
| Security policy published | info | 16/16 | 0 | 0 |
| Download volume | info | 16/16 | 0 | 0 |

## Not assessable

**Checked-in binaries**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

**Changes reviewed by a second person**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

**Dangerous CI workflow**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

**Publisher concentration**

- 12 dependencies — publishes from CI with provenance, so the effective publisher set is whoever can merge to the release branch — not externally observable: `@sveltejs/vite-plugin-svelte`, `@tanstack/svelte-virtual`, `@tauri-apps/api`, `@tauri-apps/cli`, `@testing-library/svelte`, `eslint-plugin-svelte` and 6 more

**CI token permissions**

- 3 dependencies — OpenSSF Scorecard has no report for this repository: `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest`

## Method and caveats

- cache directory ownership was not verified: os.getuid is POSIX-only, so a cache at C:\Users\mfayi\AppData\Local\Temp\supply-chain-risk-auditor-cache owned by another user would not be detected on this platform. Keep the cache under your own user profile, or pass --cache with a private path.
- Repository-level criteria (archived, maintenance activity, security policy, and the Scorecard checks) describe the source repository rather than the package. 16 dependencies resolve to 14 distinct repositories, so one repository can appear as several findings. Shared: github.com/eslint/eslint, github.com/tauri-apps/tauri
- Optional tooling detected: npm. Not installed, so not used: bundler-audit, cargo-audit, osv-scanner, pip-audit.
- Every criterion except advisories applies to direct dependencies only. The 245 registry-verified packages resolved by package-lock.json were checked for known advisories at their locked versions, and for nothing else.
- HTTP sources: 67 fetched, 28 served from cache (oldest 0.0h old), 0 refetched as stale, 0 unavailable offline, 0 errors.

### 2.1 Additional npm checks run by hand
- `npm audit --audit-level=high` → `found 0 vulnerabilities`, exit `0` (npm `10.9.11`).
- Install scripts in the lockfile: exactly **one** package declares `hasInstallScript`: `fsevents@2.3.3` (optional, macOS-only, ships a prebuilt binary; not needed). The collector independently reports *Install-time script execution* assessed 16/16 direct, flagged 0.
- `npm ci --ignore-scripts` verified empirically: clean install, then `npx tauri --version` → `tauri-cli 2.13.1`. `@tauri-apps/cli` ships platform binaries as plain `optionalDependencies` (`@tauri-apps/cli-win32-x64-msvc` etc.; all 11 platform entries are present in the lockfile), so no lifecycle script is needed.
- `vite 8.4.4` (`npm ls vite` → single deduped version) is outside every affected range of `CVE-2026-140097` (`GHSA-p4f5-76q4-ffq7`).
- Zero `@tauri-apps/plugin-*` packages (asserted by `npm run security:tauri`).

## 3. Cargo — advisories (OSV batch, locked versions)

446 registry packages queried; **0 vulnerability advisories**, **3 `unmaintained` informational notices**:

| Crate | Version | Advisory | Summary (OSV) |
| :--- | :--- | :--- | :--- |
| `zbus_names` | 4.3.5 | `RUSTSEC-2026-0371` | `zbus_names` is unmaintained |
| `zvariant` | 5.15.1 | `RUSTSEC-2026-0370` | `zvariant` is unmaintained |
| `zvariant_derive` | 5.15.1 | `RUSTSEC-2026-0372` | `zvariant_derive` is unmaintained |

Provenance (Linux target only): `cargo tree --target x86_64-unknown-linux-gnu -i zvariant` → `zvariant 5.15.1` ← `zbus 5.19.0` ← `tauri-plugin-notification 2.8.1`, `tauri-plugin-opener 2.7.3`, `tauri-plugin-single-instance 2.5.5`. On `x86_64-pc-windows-msvc` the same query prints `warning: nothing to print` (absent). No GTK3 / WebKitGTK `unmaintained` advisory was returned by OSV for this lockfile.

**Real CI `cargo-deny` (run `50499465916`, job *Desktop Supply-Chain & Boundary Audit*, log level `warn`):**

```text
advisories ok, bans ok, licenses ok, sources ok
```

`cargo-deny` did **not** surface the three notices (its default `unmaintained` scope is workspace/direct dependencies; these are transitive). Therefore **no `ignore` entries were added** to `deny.toml` (an unneeded ignore only produces `advisory-not-detected` noise). Per-advisory rationale and review expiry, recorded here so the decision is auditable:

| Advisory | Rationale for tolerating | Review by |
| :--- | :--- | :--- |
| `RUSTSEC-2026-0370` (`zvariant`), `RUSTSEC-2026-0371` (`zbus_names`), `RUSTSEC-2026-0372` (`zvariant_derive`) | `unmaintained` notices (no vulnerability), Linux-only D-Bus stack reached through first-party Tauri plugins we cannot patch; absent from Windows/macOS builds; no alternative plugin versions exist (`notification 2.8.1`, `opener 2.7.3`, `single-instance 2.5.5` are the latest published). | **2027-03-19** (90 days), or earlier when any of the three plugins publishes a release. Escalate if a *vulnerability* advisory appears for any `zbus`/`zvariant` crate. |

## 4. Cargo — banned crates and boundaries (verbatim)

Local (`cargo tree --locked --target <t> -e normal,build -i <crate>`; `0` = `cargo tree` found no such package):

```text
x86_64-pc-windows-msvc: ring=0 reqwest=0 openssl=0 openssl-sys=0 native-tls=0
aarch64-pc-windows-msvc: ring=0 reqwest=0 openssl=0 openssl-sys=0 native-tls=0
x86_64-unknown-linux-gnu: ring=0 reqwest=0 openssl=0 openssl-sys=0 native-tls=0
aarch64-unknown-linux-gnu: ring=0 reqwest=0 openssl=0 openssl-sys=0 native-tls=0
aarch64-apple-darwin: ring=0 reqwest=0 openssl=0 openssl-sys=0 native-tls=0
x86_64-apple-darwin: ring=0 reqwest=0 openssl=0 openssl-sys=0 native-tls=0

$ cargo tree --locked -p ezdl-desktop | grep forbidden
none of dm-core dm-db dm-net dm-storage tauri-plugin-http tauri-plugin-updater present
├── dm-ipc v0.1.0 (<repo>\crates\dm-ipc)
├── dm-protocol v0.1.0 (<repo>\crates\dm-protocol)
```

CI (same run `50499465916`, all green):

```text
OK: x86_64-pc-windows-msvc has 0 matches for ring/reqwest/openssl/openssl-sys/native-tls
OK: aarch64-pc-windows-msvc has 0 matches for ring/reqwest/openssl/openssl-sys/native-tls
OK: x86_64-unknown-linux-gnu has 0 matches for ring/reqwest/openssl/openssl-sys/native-tls
OK: aarch64-unknown-linux-gnu has 0 matches for ring/reqwest/openssl/openssl-sys/native-tls
OK: aarch64-apple-darwin has 0 matches for ring/reqwest/openssl/openssl-sys/native-tls
OK: x86_64-apple-darwin has 0 matches for ring/reqwest/openssl/openssl-sys/native-tls
OK: desktop thin-client boundary verified
OK: root Cargo.lock has no desktop GUI crates
```

## 5. License hygiene (verbatim computation)

```text
NPM licenses: {'MIT': 189, 'Apache-2.0': 20, 'Apache-2.0 OR MIT': 13, 'MPL-2.0': 12, 'BSD-2-Clause': 10, 'ISC': 9, 'BlueOak-1.0.0': 3, 'BSD-3-Clause': 3, 'MIT-0': 2, 'CC0-1.0': 1}
NPM not covered by the cargo-deny allow list (informational; npm has no deny policy): [('@csstools/color-helpers', '6.1.3', 'MIT-0'), ('@csstools/css-syntax-patches-for-csstree', '1.1.17', 'MIT-0'), ('@isaacs/nonrecursive-glob-match', '1.1.9', 'BlueOak-1.0.0'), ('lightningcss', '1.33.0', 'MPL-2.0'), ('lightningcss-android-arm64', '1.33.0', 'MPL-2.0'), ('lightningcss-darwin-arm64', '1.33.0', 'MPL-2.0'), ('lightningcss-darwin-x64', '1.33.0', 'MPL-2.0'), ('lightningcss-freebsd-x64', '1.33.0', 'MPL-2.0'), ('lightningcss-linux-arm-gnueabihf', '1.33.0', 'MPL-2.0'), ('lightningcss-linux-arm64-gnu', '1.33.0', 'MPL-2.0'), ('lightningcss-linux-arm64-musl', '1.33.0', 'MPL-2.0'), ('lightningcss-linux-x64-gnu', '1.33.0', 'MPL-2.0'), ('lightningcss-linux-x64-musl', '1.33.0', 'MPL-2.0'), ('lightningcss-win32-arm64-msvc', '1.33.0', 'MPL-2.0'), ('lightningcss-win32-x64-msvc', '1.33.0', 'MPL-2.0'), ('lru-cache', '11.6.3', 'BlueOak-1.0.0'), ('minimatch', '11.0.19', 'BlueOak-1.0.0')]

CARGO (windows-x64 resolve) license counts (top): {'MIT OR Apache-2.0': 141, 'MIT': 58, 'Apache-2.0 OR MIT': 33, 'Unicode-3.0': 18, 'MPL-2.0': 5, 'Unlicense OR MIT': 4, 'MIT/Apache-2.0': 3, 'BSD-3-Clause': 2, 'Zlib': 2, 'MIT OR Zlib OR Apache-2.0': 2, 'MIT OR Apache-2.0 OR Zlib': 2, 'Unlicense/MIT': 2}
CARGO packages not satisfiable by allow-list: [('cssparser', '0.38.0', 'MPL-2.0'), ('cssparser-macros', '0.7.1', 'MPL-2.0'), ('dtoa-short', '0.3.5', 'MPL-2.0'), ('option-ext', '0.2.0', 'MPL-2.0'), ('selectors', '0.41.0', 'MPL-2.0')]
```

## 6. Findings requiring Architect awareness

| # | Finding | Evidence | Disposition |
| :-- | :--- | :--- | :--- |
| **F1** *(ACCEPTED, M2.1 sign-off)* | **`reqwest` appears in the desktop `Cargo.lock`** (`reqwest 0.13.5`, 1 entry). | `cargo tree --target aarch64-linux-android -i reqwest` → `reqwest` ← `tauri 2.13.1` (and transitively through `tauri-plugin-dialog`, `tauri-plugin-fs`, `tauri-plugin-notification`). `tauri 2.13.1` declares `reqwest ^0.13` only under `cfg(any(target_os = "android", all(target_vendor = "apple", not(target_os = "macos"))))` (crates.io dependency metadata). `ring`, `openssl`, `openssl-sys`, `native-tls` are **absent** from the lockfile. | Not compiled or linked on any Tier-1 desktop target (0 matches on all 6 targets, local + CI); `cargo-deny` evaluates only `[graph].targets`. Same class as the root workspace's inactive `wasm32` `ring` entry (Phase 1 spec note). Consequence: a literal "no `reqwest` string in `Cargo.lock`" assertion is impossible for any Tauri v2 app; the guarantee is enforced **per Tier-1 target** (`cargo tree` + `cargo deny`). `check-tauri-security.mjs` was adjusted accordingly (documented in-script). |
| **F2** *(RULING: keep `engines.node >= 22.12`; CI runs Node 22.x >= 22.18)* | `eslint@10.17.0` → `file-entry-cache` → `flat-cache` → `cacheable` pulls `hashery@3.0.6` (`engines.node >=22.18`) and `hookified@3.3.0` (`>=22.18.0`); local Node is `v22.17.0` → `EBADENGINE` *warnings* (install and lint succeed). | `npm ls hashery hookified`; npm warn output. | `package.json` keeps the locked `engines.node >=22.12` for the app itself; CI uses `actions/setup-node` `22` (latest 22.x, `>=22.18`). Developers on `22.12–22.17` see a harmless warning. Architect may raise `engines.node` to `>=22.18`. |
| **F3** | **Five MPL-2.0 crates** (`cssparser 0.38.0`, `cssparser-macros 0.7.1`, `dtoa-short 0.3.5`, `option-ext 0.2.0`, `selectors 0.41.0`) enter via Tauri's HTML/CSS handling; the project allow-list has no MPL-2.0. | `cargo metadata` license computation (§5). | Added **five per-crate `[licenses].exceptions`** in the desktop `deny.toml` (license exceptions, **not** ban exceptions; CI `licenses ok`). MPL-2.0 is weak file-level copyleft, unmodified crates.io sources; not on the prohibited list (GPL/AGPL/LGPL, UnRAR, Slint). **APPROVED by the Principal Architect (M2.1 sign-off).** Any new MPL crate fails CI. (npm `lightningcss` MPL-2.0 is a Vite build-time dev dependency, not shipped.) |
| **F4** *(APPROVED, review by 2027-03-19; `cargo audit --deny warnings` ignores exactly these 3 IDs in CI)* | Three Linux-only `unmaintained` D-Bus notices (§3). | OSV; CI `cargo-deny` did not flag. | Tolerated with review date **2027-03-19**; no ignore entries. |
| **F5** | OpenSSF Scorecard *Binary-Artifacts*: `@tauri-apps/api` 7/10, `@tauri-apps/cli` 7/10, `vite` 1/10. | §2. | Upstream repository hygiene; no remediation possible downstream. `@tauri-apps/api` is the only Scorecard-flagged package that ships in the artifact. |
| **F6** | `@tanstack/svelte-virtual`, `eslint-plugin-svelte`, `vitest` have no Scorecard report; `@tanstack/svelte-virtual` publishes no security policy and has the lowest download volume (211,765/wk). Publisher concentration is unassessable for 12/16 (CI-with-provenance publishers). | §2 coverage table. | Unassessable is not risk (skill rule). `@tanstack/svelte-virtual` is the one production dependency with the weakest signals; its transitive footprint is a single package (`@tanstack/virtual-core 3.22.2`). Revisit if a replacement virtualizer is ever needed. |
| **F7** | `jsdom` pinned to `29.1.1`: latest `31.3.0` requires Node `^22.22.2 || ^24.15.0 || >=26`, above the locked `>=22.12` floor. | `npm view jsdom engines.node`. | Test-only dependency. |
| **F8** | `typescript` pinned `~6.0.3`: `typescript-eslint@8.76.0` peers `typescript >=4.8.4 <6.1.0` (TS `7.1.2` is `latest`). | `npm view typescript-eslint@8.76.0 peerDependencies`. | Locked by Gate 0.3. |

## 7. Residual risk summary

No known vulnerability advisory affects any npm package (245 transitive + 16 direct) or any Cargo crate (446) at the locked versions. Open items for the Architect: acknowledge **F3** (MPL-2.0 license exceptions) and decide whether to raise `engines.node` (**F2**). The audit must be re-run before every release (`tasks.md` M2.6) because both lockfiles will grow in M2.2–M2.6.

---

## 8. M2.6 Pre-Release Re-Audit (2026-12-20)

- **Collector timestamp:** `2026-12-20T01:11:08+00:00` (`supply-chain-risk-auditor` `collect.py` + `render.py` over `apps/desktop/package-lock.json`, 133 cached HTTP metadata responses, 0 errors).
- **Direct npm dependencies:** **16** (2 production: `@tanstack/svelte-virtual 3.14.4`, `@tauri-apps/api 2.13.0`; zero `@tauri-apps/plugin-*` npm packages). **0 known advisories.**
- **Transitive npm dependencies:** **245** registry-verified packages. **0 known advisories.**
- **`npm audit --audit-level=high`:** `found 0 vulnerabilities` (exit `0`).
- **Delta vs M2.1 baseline:** Zero new npm dependencies added across M2.2–M2.6; all previously accepted upstream findings (**F1**–**F8**) remain unchanged with zero new highs/criticals.
- **Desktop Cargo lockfile (`apps/desktop/src-tauri/Cargo.lock`):** Custom signed-manifest updater uses existing pinned `minisign-verify 0.3.2` (zero `tauri-plugin-updater`, zero `reqwest`, zero `ring`, zero `openssl-sys`, zero `native-tls` across all 6 Tier-1 targets). Authoritative `cargo-deny` + `cargo-audit` results are enforced on every CI run (see M2.6 CI run link in `audit_m26_review.txt`).
- **Release workflow (`release.yml`):** Tag-triggered (`v*.*.*`) + `workflow_dispatch(dry_run: true)` only, `permissions: contents: read` default, all 9 GitHub Actions pinned to live `gh api`-verified 40-char commit SHAs, `< 20,000,000` bytes installer gate, `SHA256SUMS`, conditional `MINISIGN_SECRET_KEY` detached signing of `latest.json`, and `actions/attest@1e69f48acb82d1966a394da916b4c1698aa569d6` SLSA provenance.
