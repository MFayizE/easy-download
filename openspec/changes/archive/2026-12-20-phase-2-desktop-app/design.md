# Design: Phase 2 — Cross-Platform Tauri v2 Desktop Client

> **Evidence policy.** Every version/dependency fact below was queried live on **2026-12-19** (crates.io API, npm registry, GitHub Advisory API, local `cargo tree` against throw-away scratch crates kept *outside* the repository). Items I could not verify are marked **UNVERIFIED** and carry an explicit verification step in `tasks.md`. Nothing here was guessed.

## Locked Gate-0 Decisions (Principal Architect review: APPROVED 10/10)

| Gate | Decision |
| :-- | :-- |
| 0.1 / D2 | **Option 1 LOCKED** — Rust-side `minisign-verify 0.3.2` signed-manifest + monotonic verification via `ezdl-daemon`/`dm-net`; zero `tauri-plugin-updater`, zero `reqwest`, zero `ring`; closes `CVE-2026-95624`/`95625`. ADR-005 Addendum in `docs/architecture/03_DEPENDENCY_EVALUATION_AND_ADRS.md`. |
| 0.2 / D3 | **Workspace exclusion LOCKED** — root `exclude = ["fuzz", "apps/desktop/src-tauri"]`; independent `Cargo.lock` and `deny.toml` with identical bans over all 6 Tier-1 targets. |
| 0.3 / D1-R1 | **Toolchain LOCKED** — `npm >= 10.9` (no `pnpm`), Node `>= 22.12`, `typescript ~6.0.3`, `vite 8.4.4`, `svelte 5.61.1`, `@tanstack/svelte-virtual 3.14.4`. |
| 0.4 / D7 | **G1–G5 & G7 APPROVED**, additive-only. |
| 0.5 / OQ-06 | **Signing posture LOCKED** — unsigned pre-release builds + `SHA256SUMS` + `actions/attest` SLSA provenance until certificates exist (pre-v1.0); maintainer `MFayizE` owns the release minisign key; Phase 2 development uses a clearly labelled **dev/test** public key. |
| T1 | `opener`/`dialog`/`notification` plugins are **Rust-side only**; zero `@tauri-apps/plugin-*` npm packages; `opener:*` banned alongside `http:*`/`fs:*`/`shell:*`/`dialog:*`/`updater:*`. |
| T2 | CSP adds `style-src-elem 'self'` + `style-src-attr 'unsafe-inline'` (style attributes only). |
| T3 | `dm-db` FTS5 test: strict `< 50 ms` p95 locally; `150 ms` shared-VM ceiling only when `CI` env var is set; `BENCH-06` stays `< 50 ms`. |

## Context

Phase 1 produced `ezdl-daemon` + `ezdl` over a hardened local `/v1/...` HTTP+WebSocket API (UDS / Windows Named Pipe, 256-bit bearer token). `dm-ipc` already ships a `client` feature (`hyper` + `hyper-util` + `tokio-tungstenite`, no TLS stack). Phase 2 puts a Tauri v2 desktop shell on top of that contract. The design goal is that the desktop app is *replaceable glue*: all download logic, persistence and policy stay in the daemon; the UI adds presentation, tray lifecycle, and OS integration.

## Goals / Non-Goals

**Goals:** thin-client architecture; locked SLOs (tray-idle `< 40 MB`, active `< 180 MB`, installer `< 20 MB`, `60 fps` @ 50 k rows); no new banned crates anywhere in the shipped binary graph; non-downgradable updates; reproducible, provenance-attested releases.

**Non-Goals:** see `proposal.md`. Additionally: no new transport, no embedded daemon-in-process mode (the daemon stays a separate process so a UI crash never kills a download), no Electron-style Node runtime.

---

## D1. Verified Toolchain & Version Matrix (verbatim)

### D1.1 Local machine (`Windows 11 Home 10.0.26300`)

```text
$ node -v      -> v22.17.0
$ npm -v       -> 8.19.2
$ pnpm -v      -> /usr/bin/bash: line 1: pnpm: command not found
$ corepack --version -> 0.33.0
$ rustc --version    -> rustc 1.100.1 (20ddd0171 2026-11-25)
$ cargo --version    -> cargo 1.100.1 (3acc79c0c 2026-11-05)
$ openspec --version -> 2.4.1
$ cargo deny --version -> error: no such command: `deny`   (not installed locally; runs in CI via cargo-deny-action)
```

**Assessment.** `npm 8.19.2` is two majors behind what Node `22.17.0` normally bundles (`npm 10.9.x`). Registry facts (verbatim `engines.node`): `npm@10.9.11` → `^18.17.0 || >=20.5.0`; `npm@11.21.3` → `^20.17.0 || >=22.9.0`; `npm@12.2.3` → `^22.22.2 || ^24.15.0 || >=26.0.0` (**not** usable on local Node `22.17.0`). `vite@8.4.4` requires Node `^20.19.0 || >=22.12.0`, `@sveltejs/vite-plugin-svelte@7.3.3` `^20.19 || ^22.12 || >=24`, `vitest@5.1.2` `^22.12.0 || ^24.0.0 || >=26.0.0`; Node `22.17.0` satisfies all, so **Node is fine; npm is not ideal.** npm 8 can technically install these packages, but it predates npm's fixes for cross-platform `optionalDependencies` lockfile resolution (`@tauri-apps/cli` ships 10+ per-platform optional packages, e.g. `@tauri-apps/cli-darwin-arm64`), and it would differ from the npm that GitHub's Node 22 runners provide.

**Recommendation (D1-R1, needs Architect confirmation):** stay on **npm** (no `pnpm`; one fewer supply-chain actor, `corepack`/pnpm adds nothing for a single-package app). Pin `engines: { "node": ">=22.12", "npm": ">=10.9" }` + `.nvmrc` (`22`) and have contributors run `npm i -g npm@10.9.11` (same major as CI's Node 22). `pnpm 10.34.10` (Node `>=18.12`) is the fallback if the optional-deps issue reproduces on `npm 10.9.11`. **No local tool was upgraded in this gate** (you asked to stop before any installs).

### D1.2 Latest published versions (crates.io `max_stable_version` / npm `latest`)

| Package | Latest | Requirement from brief | Status / note |
| :--- | :--- | :--- | :--- |
| `tauri` (crate) | **2.13.1** (2026-12-13) | `>= 2.13.1` | ✔ equals minimum. MSRV per crates.io for dependents ≤ `1.92` (ADR-005); desktop app is **not** bound to root MSRV `1.95` check but builds on `1.95`+. |
| `tauri-build` | **2.8.1** | — | `tauri 2.13.1` itself requires `tauri-build ^2.8.1`, `tauri-utils ~2.11.1`, `tauri-runtime ~2.13.1`. |
| `tauri-utils` | 2.11.1 | — | transitive. |
| `@tauri-apps/api` (npm) | **2.13.0** (`latest`; `next` = `3.0.0-alpha.4`) | — | npm API is 2.13.0 while crate is 2.13.1 — expected (independent release trains); keep `^2.13`. |
| `@tauri-apps/cli` (npm) | **2.13.1** (`engines.node >= 10`) | `2.13.1` | ✔. Per-platform optional binaries. |
| `tauri-plugin-dialog` | **2.9.0** | — | adopt, **Rust-side only**: invoked from Rust commands; **no** `@tauri-apps/plugin-dialog` npm package, **no** `dialog:*` capability for the WebView (Architect tightening T1). |
| `tauri-plugin-single-instance` | **2.5.5** | — | Rust-only; **no npm package exists** (`npm view @tauri-apps/plugin-single-instance` → `E404`). |
| `tauri-plugin-notification` | **2.8.1** | — | adopt, **Rust-side only**; **no** `@tauri-apps/plugin-notification` npm package, **no** `notification:*` WebView capability (T1). |
| `tauri-plugin-opener` | **2.7.3** | — | adopt, **Rust-side only**: reveal/open of Rust-validated paths from Rust commands; **no** `@tauri-apps/plugin-opener` npm package, **zero `opener:*`** WebView capabilities (T1). |
| `tauri-plugin-updater` | **2.14.1** (2026-10-28) | `>= 2.12.0` / `2.14.1` | ✔ version OK; **dependency problem — see D2**. |
| `tauri-plugin-window-state` | 2.5.1 | — | **not adopted** (D4.5). |
| `minisign-verify` | **0.3.2** | — | **zero dependencies** (verified: `cargo tree -p minisign-verify` prints only itself). |
| `svelte` | **5.61.1** (`engines.node >= 18`) | Svelte 5 | ✔ |
| `@sveltejs/vite-plugin-svelte` | **7.3.3** | — | peers: `vite ^8.0.0-beta.7 \|\| ^8.0.0`, `svelte ^5.46.4` → **requires Vite 8**. |
| `vite` | **8.4.4** (published 2026-12-15) | patched vs `CVE-2026-140097` | ✔ **not in any affected range** (see D1.3). |
| `typescript` | **7.1.2** (`latest`) / **6.0.3** (`typescript@6`) | — | ⚠ **Pin `~6.0.3`** — `typescript-eslint@8.76.0` peers `typescript >=4.8.4 <6.1.0` (verified), so TS 7.x breaks type-aware lint. `svelte-check@4.8.1` supports `^5 \|\| ^6 \|\| ^7.1`. Re-evaluate TS 7 when `typescript-eslint` supports it. |
| `@tanstack/svelte-virtual` | **3.14.4** (dep `@tanstack/virtual-core 3.22.2`) | `3.14.0+` | ✔ peers `svelte ^3.48 \|\| ^4 \|\| ^5`. |
| `vitest` | 5.1.2 | — | test runner. |
| `@testing-library/svelte` | 5.4.2 | — | component tests (peers `vite *`, `vitest *`). |
| `svelte-check` | 4.8.1 | — | |
| `eslint` / `eslint-plugin-svelte` | 10.17.0 / 3.24.1 | — | plugin peers `eslint ^8.57.1 \|\| ^9 \|\| ^10`. |
| `@playwright/test` | 1.66.1 | — | candidate for packaged-app e2e (D8). |

### D1.3 Advisory verification (GitHub Advisory DB, queried live)

| ID (alias) | Subject | Facts verified |
| :--- | :--- | :--- |
| `CVE-2026-140097` (`GHSA-p4f5-76q4-ffq7`) | **Vite dev-server RCE** (critical, published 2026-12-16) | Affected: `>=8.3.0,<8.3.7`, `>=8.2.0,<8.2.5`, `>=8.0.0,<8.1.7`, `>=7.0.0,<7.3.8`, `>=4.0.0,<6.4.6`. **`vite 8.4.4` is outside every listed range.** Only exploitable when the dev server is network-exposed (`--host`/`server.host`). Policy: Vite's `server.host` is pinned to `127.0.0.1`; CI asserts no `--host`; Tauri `devUrl` is loopback. |
| `CVE-2026-42184` (`GHSA-7gmj-67g7-phm9`) | Tauri origin confusion lets remote pages invoke IPC | `tauri >= 2.0.0, <= 2.11.0` → patched `2.11.1`. We require `>= 2.13.1`. |
| `CVE-2026-95623` (`GHSA-5gm7-pf8v-vxwc`) | `tauri-plugin-http` validates scope only on first request, not redirects | **No patched version listed.** Mitigation: ship **zero** `tauri-plugin-http`. |
| `CVE-2026-95624` (`GHSA-wqjv-7vqv-x3mj`) | updater `check` IPC accepts frontend-supplied `allowDowngrades` | **No patched version listed.** Mitigation: updater plugin JS permissions never granted; downgrade parameter unreachable. |
| `CVE-2026-95625` (`GHSA-p8c6-29q6-cqw7`) | updater signs only binary bytes; **manifest (version, URL) is unsigned** → attacker serving a manifest can force install of any *older signed* release | **No patched version listed.** The plugin cannot close this by configuration → drives D2 recommendation. |
| `CVE-2026-95626` (`GHSA-757j-xrg3-9g6p`) | nonce-based CSP is defeated by `data:`/`blob:` in `script-src` | **No patched version listed.** Mitigation: CSP forbids both; asserted in CI. |
| `CVE-2026-95627` (`GHSA-j8fp-v6pf-qx45`) | dialog plugin folder pick lets XSS force a **recursive** FS scope | **No patched version listed.** Mitigation: no FS scope, dialogs only via Rust commands, paths validated daemon-side. |

> Because five of six advisories list **no fixed version**, *version pinning alone is not a mitigation*; the design relies on **not exposing the vulnerable surface** (no http plugin, no frontend FS/dialog/updater permissions, no `data:`/`blob:`, own manifest verification). `tasks.md` M2.2 includes tests that prove each surface is absent.

---

## D2. CRITICAL — Updater Supply-Chain Resolution (ban conflict) — **DECISION REQUIRED**

### D2.1 Verified facts: what `tauri-plugin-updater 2.14.1` depends on

Source: `https://crates.io/api/v1/crates/tauri-plugin-updater/2.14.1/dependencies` + `…/2.14.1` (features), 2026-12-19.

```text
Unconditional (non-optional) normal dependencies include:
  reqwest ^0.13  (default-features = false, features = ["json","stream"])   <- ALWAYS PRESENT
  minisign-verify ^0.3, semver ^1, http ^1, tokio ^1, url ^2, infer ^0.22, tempfile ^3.20 …
  Linux:  dirs ^7 ; macOS: flate2 ^1, tar ^0.4, osakit ^0.3 ; Windows: windows-sys ^0.61
Optional:
  rustls ^0.23 (default-features = false, features = ["ring"])   <- enabled by feature `rustls-tls`
  zip ^9, tar ^0.4, flate2 ^1
Features:
  default      = ["rustls-tls", "system-proxy", "zip"]
  rustls-tls   = ["reqwest/rustls-no-provider", "dep:rustls"]     <- pulls rustls with the `ring` feature
  native-tls   = ["reqwest/native-tls"]                            <- pulls openssl (Linux) / schannel / security-framework
  native-tls-vendored = ["reqwest/native-tls-vendored"]
  system-proxy = ["reqwest/system-proxy"]
  zip          = ["dep:zip","dep:tar","dep:flate2"]
```

For reference, `tauri 2.13.1` itself depends on `reqwest ^0.13` and `rustls ^0.23 (ring)` **only** under `cfg(any(target_os="android", all(target_vendor="apple", not(target_os="macos"))))` — i.e. mobile only; **not** on Windows/macOS/Linux desktop.

### D2.2 Empirical `cargo tree` evidence (scratch crates outside the repo; Windows x64, macOS ARM64, Linux x64; `-e normal,build`)

All four share: `tauri 2.13.1 (default-features=false; features wry, tray-icon, compression)` + `dialog 2.9.0` + `single-instance 2.5.5` + `notification 2.8.1` + `opener 2.7.3`.

| Scratch | Extra dependencies | `ring` | `reqwest` | `openssl` | `native-tls` | `aws-lc-rs` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **A** | *(none — shell + 4 plugins)* | 0 | 0 | 0 | 0 | 0 |
| **B** | `tauri-plugin-updater = "2.14.1"` (defaults) | **`ring v0.17.14`** | **`reqwest v0.13.5`** | 0 | 0 | 0 |
| **C** | `tauri-plugin-updater` `default-features = false` | 0 | **`reqwest v0.13.5`** | 0 | 0 | 0 |
| **D** | C + `reqwest 0.13` `default-features=false, features=["rustls"]` | 0 | **`reqwest v0.13.5`** | 0 | 0 | `aws-lc-rs v1.20.0` |
| **E** | A + `minisign-verify 0.3.2` + `dm-ipc` (`client`) + `dm-protocol` (path deps to this repo) | 0 | 0 | 0 | 0 | 0 |

(The same result held on all three target triples tested: `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`. `aarch64-pc-windows-msvc`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin` were **not** individually run — **UNVERIFIED**, covered by M2.1's `cargo deny [graph].targets` over all 6.) Package counts (Windows target, `cargo tree --prefix none | sort -u`): A = 294, E = 344 unique crates.

**Reading the table:** (1) A shows the Tauri desktop shell and the four plugins we actually need are clean. (2) The updater plugin makes `reqwest` *unavoidable* (B, C, D) — there is no feature combination that removes it. (3) Default features add `ring` (B). (4) With defaults off (C) the plugin has **no TLS provider at all**; it would need `native-tls` (→ `openssl`/`openssl-sys` on Linux, banned) or a hand-wired `rustls` provider as in D. (5) D reaches **zero `ring`** by supplying `aws-lc-rs` through our own `reqwest` feature, but `reqwest` remains in the graph; whether the plugin's HTTPS path then *functions at runtime* with that provider selection is **UNVERIFIED** (no runtime test was run — it would require building it).

### D2.3 Options

**Option 1 — Exclude `apps/desktop/src-tauri` from the root workspace AND replace the updater plugin with Rust-side signed-manifest verification (no `tauri-plugin-updater`, no `reqwest`, no `ring`). — RECOMMENDED**

- *Workspace exclusion* is required under **every** option (see D3): it keeps Tauri's ~300–450 crates (incl. Linux `gtk3-rs`, `webkit2gtk`) out of the root `Cargo.lock`/`deny.toml`, so Phase 1 CI and its `cargo tree -i ring` assertions are untouched.
- *Updater replacement* ("verify-then-handoff"):
  1. **Download via our own engine.** The desktop Rust backend asks the daemon (`POST /v1/downloads`, with `expected_checksum`, dedicated `dest_dir`) to fetch the manifest and installer. Thus update traffic automatically gets the audited path: `dm-net` (`hyper` + `rustls` + `aws-lc-rs` + platform verifier), SSRF/redirect sanitization (`CVE-2026-64684`), resumability, MOTW, atomic rename — **zero new HTTP/TLS code in the desktop binary** (Scratch E has no `hyper-rustls`, `rustls`, `aws-lc-rs`).
  2. **Signed manifest, not just signed binary.** The release pipeline publishes `update-manifest.json` plus `update-manifest.json.minisig` (minisign/Ed25519 over the *manifest bytes*). Manifest fields: `schema`, `channel`, `version` (SemVer), `min_supported_version`, `issued_at` (RFC 3339), and per-platform `{ url, size, sha256, blake3, installer_kind, minisig }`. The desktop verifies (a) the manifest signature with the **compiled-in public key** via `minisign-verify 0.3.2` (zero deps), (b) `version > current_version` **and** `version >= persisted highest_seen_version` (strictly monotonic; persisted in `ui-state.json`/`update-state.json`), (c) `issued_at` not older than the last accepted manifest, (d) channel matches, (e) the downloaded artifact's SHA-256/BLAKE3 equals the signed manifest entry *and* the artifact's own minisign signature verifies. This closes `CVE-2026-95625` (manifest now authenticated) and `CVE-2026-95624` (no frontend-reachable downgrade flag exists; there is no updater IPC at all).
  3. **Install = handoff, not self-replace (Phase 2).** After verification the shell shows *"Update X.Y.Z verified — Install & restart"*. Windows: launch the verified signed NSIS installer (or MSI) with the user's consent via a Rust command (not the WebView); macOS: reveal/open the verified DMG; Linux: AppImage replace-in-place only when the running binary is a user-writable AppImage, otherwise reveal the DEB/RPM for the package manager. Auto-replace of `.app` bundles (what the plugin does) is deferred; it is the main functionality given up (see trade-offs).
  4. **No update check without consent policy.** Manual "Check for updates" + optional once-per-day auto-check (default **off**; opt-in). No telemetry beyond fetching the manifest URL.
- *Facts:* Scratch E (shell + 4 plugins + `minisign-verify` + `dm-ipc[client]` + `dm-protocol`) → **0** `ring`, **0** `reqwest`, **0** `openssl`, **0** `native-tls`, **0** `aws-lc-rs` on all three tested triples. The desktop `deny.toml` can therefore keep **the same ban list as the root** (no exceptions).
- *Costs:* ~400–600 LOC of Rust + tests (signature/monotonic logic, platform handoff); no in-place self-update of macOS `.app`/Windows without installer UI in Phase 2; must own manifest generation in `release.yml` (`minisign` signing key in GitHub Environment secrets, public key in source).

**Option 2 — Keep `tauri-plugin-updater >= 2.14.1` isolated in `apps/desktop/src-tauri` (own `Cargo.lock` + own `deny.toml`).**

- Requires `default-features = false` **plus** a self-wired TLS provider: either `native-tls` (`openssl` on Linux — violates ADR-002) or Scratch **D** (`reqwest` with `rustls` → `aws-lc-rs`; zero `ring`, but `reqwest` stays → violates ADR-001 for the desktop graph). The desktop `deny.toml` would need a documented **exception for `reqwest`** (and its transitive `hyper-rustls`/`rustls`/`aws-lc-rs` stack, which would then be a *second, un-audited TLS stack* parallel to `dm-net`).
- Closing `CVE-2026-95624` requires never granting `updater:allow-check` to the WebView and wrapping updates in Rust commands (a custom version comparator against a persisted high-water mark can be supplied from Rust; exact builder API **UNVERIFIED** in `2.14.1`). **`CVE-2026-95625` stays open**: the plugin authenticates only the binary bytes, not the manifest, so an attacker who controls the manifest response can label an *older, validly-signed* installer with a *higher* `version`; every version check (stock or custom comparator) then passes because it trusts that unsigned field. Only a signed manifest or an in-artifact version check can detect it — which is exactly what Option 1 adds.
- Pros: stock UX incl. macOS `.app` replacement, less code. Cons: second TLS/HTTP stack in the release binary (installer size, audit surface), `reqwest` ban exception, residual rollback risk, runtime viability of config D **UNVERIFIED**.

### D2.4 Recommendation & what the Architect must lock

| | Option 1 (recommended) | Option 2 |
| :--- | :--- | :--- |
| `reqwest` in desktop graph | 0 (verified) | present (verified) |
| `ring` | 0 | 0 only with config D (verified tree); default features → present (verified) |
| `openssl`/`native-tls` | 0 | 0 only with config D |
| Root `deny.toml` changes | none | none (workspace excluded) |
| Desktop `deny.toml` | same bans, zero exceptions | exception for `reqwest` (+ vetting a 2nd TLS stack) |
| `CVE-2026-95624` | closed (no updater IPC) | closed only by never granting JS perms |
| `CVE-2026-95625` | **closed** (signed manifest + monotonic) | **open/partially mitigated** |
| Extra code | ~500 LOC Rust | ~100 LOC |
| In-place auto-install | handoff only in Phase 2 | plugin-native |

**Decision requested:** lock **Option 1**. If the Architect prefers stock auto-install UX, fall back to **Option 2 with config D**, accepting a recorded `reqwest` exception and the residual `95625` risk; in that case a runtime smoke test of the updater over HTTPS with the `aws-lc-rs` provider becomes a blocking M2.5 gate.

---

## D3. Workspace Topology & Boundaries

- Root `Cargo.toml`: `exclude = ["fuzz", "apps/desktop/src-tauri"]` (adds one entry). `apps/desktop/src-tauri/Cargo.toml` declares its **own** `[workspace]` table, its own `Cargo.lock`, `rust-toolchain`-compatible MSRV (`1.95`, builds on stable), `edition = "2024"`.
- Desktop depends on `dm-ipc` (`default-features = false, features = ["client"]`) and `dm-protocol` via **path** dependencies (version-pinned `version = "0.1.0"` as Phase 1 CI fix `aff9c66` requires). Verified in Scratch E: path deps into the root workspace resolve with `workspace = true` inheritance intact.
- Desktop `deny.toml`: same `[bans]` (`ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`) and `[graph].targets` (all 6 Tier-1); advisories run in CI. **UNVERIFIED:** the Linux `gtk3-rs`/`webkit2gtk` stack historically carries *unmaintained* RustSec notices; `cargo-deny` is not installed locally so this could not be tested. M2.1 runs `cargo deny` first and any `ignore` entry must be individually justified with a reviewed reason and expiry — no blanket ignores.
- ADR-009's acyclic 9-crate rule is untouched: desktop is a leaf application depending *inward* on `dm-ipc`/`dm-protocol` only; it must **not** depend on `dm-core`, `dm-db`, `dm-net`, `dm-storage` (asserted by `cargo tree` test in CI).
- Frontend lives in `apps/desktop/` (`package.json`, `vite.config.ts`, `src/`), Rust backend in `apps/desktop/src-tauri/`.

## D4. Architecture

### D4.1 Process model
```text
 ┌────────── ezdl-desktop (Tauri, Rust) ─────────┐        ┌──────── ezdl-daemon ────────┐
 │  WebView (Svelte)  ⇄  Tauri IPC (commands/    │  UDS / │  /v1 HTTP + WS (bearer)      │
 │  no tokens/sockets    events, capability-     │  Named │  dm-core · dm-db · dm-net…   │
 │  no FS                gated)                  │  Pipe  │                              │
 │                      dm-ipc[client] ──────────┼───────►│                              │
 └───────────────────────────────────────────────┘        └──────────────────────────────┘
```
- The daemon is spawned/adopted by the Rust backend (reuse the Phase 1 lockfile + `GET /v1/health` + backoff-connect logic; same discovery as `ezdl`). If a daemon is already running (e.g. started by CLI) it is *adopted*, never double-started. On app quit the daemon keeps running unless the user chose "Quit and stop daemon" (setting; default: **keep running if downloads are active**, prompt).
- The bearer token is read by the Rust backend from the `0600` token file and kept in `Redacted<…>` memory only. The WebView receives **view-model structs** (ids, filenames, numbers) via Tauri commands/events and *cannot* request arbitrary daemon routes — Rust exposes a fixed command set (`list_downloads`, `pause`, `resume`, `search_history`, `rules_*`, `settings_*`, …), each validating its arguments.

### D4.2 WebSocket bridge & backpressure
- One WS connection (`/v1/events?interval_ms=100`) owned by Rust. Rust coalesces `ProgressBatch` frames to the UI at ≤ 10 Hz by merging per-id (latest wins) into a bounded map, then emits a single Tauri event `progress` (`serde_json` payload ≤ 64 KiB; batches larger are split). `StateChanged`/`Completed`/`DownloadFailed`/`SmartRefreshRequired` are forwarded immediately and trigger toasts/notifications per mode.
- **`Lagged { missed }`**: Rust discards its pending map, performs one `GET /v1/downloads` windowed resync (current filter + visible window), and emits `resync` so the UI replaces only affected rows. The daemon broadcast capacity is `256` (`EVENT_CHANNEL_CAPACITY` in `crates/dm-daemon/src/orchestrator.rs:56`; the `dm-ipc` integration test uses `64` — both exercise `Lagged`).
- WS drops ⇒ exponential reconnect (250 ms → 5 s) with the *Disconnected* banner; on reconnect always resync.
- When the window is destroyed (tray mode) the Rust backend **unsubscribes** from `/v1/events` detail frames and keeps only a cheap `interval_ms=1000` subscription (needed for tray tooltip speed + notifications), or none if notifications are off.

### D4.3 Frontend
- Svelte 5 (runes) + Vite 8 + TypeScript `~6.0.3` strict, **no UI component library, no CSS framework** (tokens in `docs/design/MASTER.md`), single inline SVG icon sprite. Bundle budget JS ≤ 120 KB gzip / CSS ≤ 20 KB gzip (asserted at build).
- State: per-row `$state` records in a `Map<string, Row>` windowed cache (see MASTER §5.2); virtualization with `@tanstack/svelte-virtual` `createVirtualizer`, fixed `estimateSize`, `overscan 12`.
- Testing: `vitest` + `@testing-library/svelte` for components, a **mock Tauri IPC** adapter (`@tauri-apps/api/mocks`) for contract tests, and packaged-app e2e (Playwright with the Tauri WebDriver where supported; **UNVERIFIED** on macOS — WKWebView has no official WebDriver; mac smoke falls back to Rust-side integration + screenshot-less launch/health checks).

### D4.4 Tray lifecycle (`window.destroy()`)
`CloseRequested`/minimize → (1) persist geometry & UI state synchronously, (2) `window.destroy()` (not `hide`) so the WebView process is freed, (3) tray icon with menu (Show, Pause all/Resume all, Silent mode, Quit), left-click/double-click or single-instance relaunch → `WebviewWindowBuilder::from_config`/builder with restored geometry, then full resync. Tray tooltip shows `global_bps` (fed by the 1 Hz subscription). *Linux:* tray requires AppIndicator/StatusNotifier; when unavailable the app falls back to normal minimize (documented). The 150–300 ms restore cost is the ADR-005 trade-off; M2.6 measures it.

### D4.5 Window geometry & portable mode
- Own `ui-state.json` (tiny, schema-versioned) instead of `tauri-plugin-window-state 2.5.1`: we must save *before* `destroy()`, validate monitors, and be portable-aware; ~80 LOC avoids one dependency and a JS-permission surface.
- Portable mode: `AppDirectoriesOverride` (set on `Context::config_mut()`, per ADR-005) points `app_local_data_dir`/config at `./data/` when the daemon reports `portable: true` or the `portable` marker/flag is present; `WebviewWindowBuilder::data_directory` left unset on Windows/Linux. **macOS caveat (ADR-005):** WKWebView does not accept arbitrary `data_directory`; WebView storage uses a `profileIdentifier`-isolated store in the OS location, so "portable" on macOS covers daemon DB/config/logs and desktop `ui-state.json` but **not** WebKit's own cache — documented in the Settings → About page and release notes. **UNVERIFIED:** exact `AppDirectoriesOverride`/`profileIdentifier` API shape in `tauri 2.13.1` (not inspected in this gate; the text follows ADR-005); the M2.1 spike must confirm and record it.

## D5. Security Hardening (concrete)

- **Capabilities:** one capability file for the main window: `core:default` minus unneeded, `core:event:allow-listen`, custom app commands (each `allow-*` explicit). **Denied/absent (CI-asserted):** `http:*`, `fs:*`, `shell:*`, `dialog:*`, `opener:*`, `notification:*`, `updater:*` — `tauri-plugin-opener`, `tauri-plugin-dialog` and `tauri-plugin-notification` are used **strictly from Rust commands** and their JS packages are never installed (`package.json` contains **zero** `@tauri-apps/plugin-*`). Windows `dragDropEnabled` handled in Rust (drop basket) and forwards **only validated URL strings**.
- **CSP** (set in `tauri.conf.json` `app.security.csp`; Architect tightening T2): `default-src 'none'; script-src 'self'; style-src 'self'; style-src-elem 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. **`data:` and `blob:` are forbidden in `script-src`** (and avoided in `img-src`; if ever needed, `img-src 'self'` only). `style-src-attr 'unsafe-inline'` is allowed **only** for style *attributes* (needed by `@tanstack/svelte-virtual` inline `transform: translateY(...)` and progress `scaleX(...)`); `<style>` elements and scripts stay locked to `'self'` (`style-src`/`style-src-elem 'self'`, no `'unsafe-inline'`, no `'unsafe-eval'`). Svelte compiled CSS is emitted as files. `dangerousDisableAssetCspModification` stays unset.
- **Navigation:** `on_navigation` allows only the app origin (`tauri://localhost` / `http://tauri.localhost`) and the dev URL in debug; **everything else is denied and never opened in-app** (Rust commands call `opener` to reveal/open *Rust-validated* paths only — never from JS; there are no remote hyperlinks in the UI). New-window requests are denied. `CVE-2026-42184` fixed in `>= 2.11.1`; `Cargo.toml` pins `tauri = ">=2.13.1, <2.14"`; any minor bump re-runs the security assertions and advisory check.
- **Dialogs/paths (`CVE-2026-95627`):** the WebView calls Rust commands (`pick_directory`, `pick_file`) that open the native dialog in Rust (`tauri-plugin-dialog` is never exposed to JS), return a display string, and register the choice for *this request only*; the daemon is the authority that validates `dest_dir`/`target_dir`/`new_path` (`SafeDestPath` etc.).
- **IPC argument validation:** every command takes typed structs (`serde(deny_unknown_fields)`), bounded lengths (URL ≤ 8 KiB, ids = UUID/ULID regex), and rate-limits bulk operations.
- **Secrets:** token never crosses into JS; no auth headers displayed (the daemon already omits them); crash logs redact via `Redacted<T>`.
- **Single instance:** `tauri-plugin-single-instance 2.5.5` forwards `argv` (URLs / `ezdl://`-style handoff deferred) to the running instance; the forwarded arguments are validated as URLs only.
- **npm supply chain:** `package-lock.json` committed; `npm ci --ignore-scripts` in CI (then run only the whitelisted `tauri` binary), exact-pinned direct deps, `supply-chain-risk-auditor` run at M2.1 and before each release (checks lockfile advisories, abandoned upstreams, publisher concentration, install scripts); `npm audit --audit-level=high` gate; Renovate/Dependabot limited to security updates. Provenance `npm audit signatures` where supported.

## D6. Routing, Scheduling & Throttling (architecture)

- **Authority stays in the daemon.** The UI edits state; `dm-core`/`dm-daemon` enforce it. Speed curves & schedule are persisted in the daemon `settings` store and evaluated by the daemon's clock (local timezone, DST-aware), so limits still apply when the window is destroyed or the UI is closed.
- **Adaptive throttle** reuses the Phase 1 controller signal already in `04_CORE_ENGINE_DESIGN.md` (`RTT_ewma` vs `RTT_base`, bufferbloat threshold `1.50×`): a *global ceiling governor* lowers `global_max_bps` target when RTT inflation persists and restores it with hysteresis (AIMD on the ceiling, `T_epoch = 2 s`). No active-window/process inspection (Wayland/macOS permission walls — scope table row 4 of `01_PRODUCT_SCOPE_AND_SLOS.md`). Optional per-OS "fullscreen app" detectors remain **deferred** opt-in plugins.
- **`pause_all()` fix (Phase 1 minor):** in `orchestrator.rs` (`fn pause_all`, ~line 1772) the pending queue is `clear()`-ed without persisting `Paused` for the queued ids or emitting `StateChanged`, and the returned count only covers *running* tasks. Fix: drain `pending_queue` ids, `update_state(id, Paused, dirty=false)` for each, emit `StateChanged{Queued→Paused}`, include them in the count, make `resume-all` re-admit them in original order. Regression tests: (a) N queued + M running → all N+M `Paused` in SQLite and via `GET`, (b) daemon restart keeps them `Paused` (not auto-resumed), (c) `StateChanged` events delivered.

## D7. `/v1` Gaps Found While Specifying the UI — **G1–G5 & G7 APPROVED (Gate 0.4); additive only**

> All new request/response fields MUST be additive and declared `#[serde(default, skip_serializing_if = "Option::is_none")]` (or `#[serde(default)]` for collections) so Phase 1 clients and the `ezdl` CLI keep working unchanged. G6 needs no change. G2 is resolved by adding the `RuleApplied` variant to `DownloadEvent` (doc 06 already documents it).

Verified against `crates/dm-ipc/src/server.rs` routes and `crates/dm-protocol/src/v1.rs` on 2026-12-19:

| # | Gap | Evidence | Proposed additive change |
| :-- | :-- | :-- | :-- |
| G1 | Sidebar needs per-state / per-category **counts** | `GET /v1/downloads` returns items + `next_cursor` only | `GET /v1/stats` → `{ counts_by_state, counts_by_category, global_bps, active, queued }` — **APPROVED (Gate 0.4)** |
| G2 | `RuleApplied` listed in doc 06 §3.3 but **absent** from `DownloadEvent` enum | enum has 7 variants (no `RuleApplied`) | add variant or amend doc — **APPROVED (Gate 0.4)** |
| G3 | Rules have `GET/POST/DELETE` only; editor needs **update** + **dry-run preview** | routes: `/v1/rules`, `/v1/rules/{id}` (DELETE only) | `PUT /v1/rules/{id}`, `POST /v1/rules/preview` — **APPROVED (Gate 0.4)** |
| G4 | No **schedule / speed-curve / adaptive-throttle** settings or status | `SettingsView` has `global_max_bps` only | `GET/PUT /v1/schedule`, `GET /v1/throttle` (+ `throttle` field in `ProgressBatch`) — **APPROVED (Gate 0.4)** |
| G5 | Protocol (`h1/h2/h3`) only in `ProgressBatch` items; **MOTW applied** not exposed | `DownloadSummary`/`DownloadDetail` lack both | add `protocol`, `motw` to `DownloadDetail` — **APPROVED (Gate 0.4)** |
| G6 | `speed_bps`, `eta` not in list items | only in `ProgressBatch` | UI derives from events; acceptable, no change |
| G7 | `pause-all`/`resume-all` routes exist but are not in doc 06 route table | `server.rs:240,242` | amend doc 06 — **APPROVED (Gate 0.4)** |

## D8. Release Pipeline & CI Design

- **`release.yml`** (trigger: `push` tags `v*`; `permissions: {}` at workflow level, per-job minimal): build matrix `windows-latest` (x64; ARM64 best-effort), `macos-15` (arm64) + `macos-15-intel`, `ubuntu-22.04`/`ubuntu-22.04-arm` (AppImage/DEB/RPM). Build `ezdl-daemon` from the root workspace and place as the Tauri sidecar (`externalBin`, target-triple suffix); build frontend with `npm ci --ignore-scripts`; build via `tauri build` (invoked through the pinned `@tauri-apps/cli`, or `tauri-apps/tauri-action` latest `action-v1.0.1` **SHA-pinned** — decide in M2.6 after reviewing its permissions). All third-party actions **pinned to full commit SHA** (latest at authoring: `actions/attest v4.2.2`, `actions/setup-node v7.2.0`, `actions/upload-artifact v7.0.2`, `actions/download-artifact v8.0.2`; SHAs resolved when authoring the workflow, with `# vX.Y.Z` comments as in `ci.yml`).
- **Sign/attest:** `SHA256SUMS` over all installers; `actions/attest` (SLSA build provenance, needs `id-token: write`, `attestations: write`, `contents: read` only in the attest job); Authenticode / Developer ID / notarization **only when signing secrets exist** — per locked OQ-06 (Gate 0.5) Phase 2 ships **unsigned pre-release** builds with `SHA256SUMS` + SLSA provenance until certificates exist (pre-v1.0); the release minisign key is owned by maintainer `MFayizE` and lives in a protected GitHub *Environment*; Phase 2 development uses a clearly labelled dev/test public key compiled in under a `dev-update-key` feature that release builds refuse.
- **Size gate:** a script sums the *compressed installer* file sizes per platform and fails if any `>= 20 MB` (20 × 1000² bytes; stricter reading; the exact byte threshold is a constant in the script). **Sizing data point (measured):** `target/release/ezdl-daemon.exe` = **14,459,392 bytes (13.8 MiB) uncompressed on Windows x64** from the Phase 1 build. Bundled sidecar + Tauri shell + frontend must compress under 20 MB; installer compression (NSIS LZMA / DMG / AppImage zstd) typically shrinks Rust binaries substantially but **this is UNVERIFIED for the combined installer** — M2.1 produces the first measurement and M2.6 enforces it. Headroom exists: the root `Cargo.toml` and `crates/dm-daemon/Cargo.toml` define **no `[profile.release]`** (verified by grep: no `profile` section), i.e. no LTO, `codegen-units = 16`, no `strip`, `panic = unwind`. If the gate fails, the first levers are `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"` for the *release-desktop* profile (any `panic = "abort"` change needs an Architect check against the daemon's crash-recovery assumptions) before touching sidecar features.
- **`frontend-ci`** (added to `ci.yml`, PR + main): `setup-node` (`22`), `npm ci --ignore-scripts`, `tsc --noEmit` (via `svelte-check`), `eslint`, `vitest run`, `vite build` size assertion, `npm audit --audit-level=high`, `npm audit signatures` (best-effort), and **Tauri security assertions** (script parses `tauri.conf.json` + `capabilities/*.json`: CSP has no `data:`/`blob:` in `script-src`, no `unsafe-eval`, no `http:`/`ws:` remote in `connect-src`; no `http`, `fs`, `shell`, `updater` permission identifiers; `tauri-plugin-http` absent from `Cargo.lock`; `dangerousRemoteDomainIpcAccess` absent), plus the desktop `cargo deny check` and `cargo tree -i ring/reqwest/openssl/native-tls` zero-match on the 6 Tier-1 targets. A `desktop-rust` job builds/tests `apps/desktop/src-tauri` on the 6-target matrix subset that has WebView toolchains (Linux requires `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev` etc. — exact package names verified in M2.1).

## D9. SLO Measurement Method (Windows/macOS/Linux)

- **Tray-idle combined memory (`< 40 MB` SLO):** strict `sum(WorkingSet64)` (decimal MB) on Windows / RSS on Unix across desktop shell + any WebView helper processes + `ezdl-daemon` (window destroyed, ≥ 30 s settle, `0` active downloads, `0` `conhost.exe` after switching `spawn_detached_background` to `DETACHED_PROCESS`).
- **Active-window combined memory (`< 180 MB` SLO):** cross-platform de-duplicated memory so multi-process WebView2 helpers do not 6× double-count shared `msedge.dll` pages: **Windows** = sum of **Private Working Set** (`WorkingSetPrivate`, matching Task Manager's Memory column), **Linux** = sum of **PSS** (`/proc/<pid>/smaps_rollup`), **macOS** = sum of **`phys_footprint`** (Activity Monitor). Always print raw `sum(WorkingSet64)` alongside the de-duplicated total for full transparency. Sampled with a Rust/OS test harness at 1 s over a 60 s steady-state window (50,000 seeded history rows + 4 active loopback downloads, window visible); report p50/max.
- **Cold tray restore latency:** empirical Windows WebView2 restore measured `~350–400 ms` (`349–364 ms` in-process build+show; target `< 500 ms`, replacing the earlier unmeasured `150–300 ms` estimate; see ADR-005 note).
- **fps:** the packaged app runs a scripted scroll over 50 k rows; `PerformanceObserver`/`requestAnimationFrame` deltas computed in-page and written to a file by a Rust command in a `--bench-ui` build flag *excluded from release builds*.
- **Honesty rule:** reported numbers are verbatim measurements with hardware recorded (as `docs/benchmarks/phase-1-baseline.md`), appended as `docs/benchmarks/phase-2-desktop.md`. Where a CI runner cannot measure a metric (e.g., headless macOS WebView fps), the report says so instead of estimating.

## Risks / Trade-offs

- **Updater ban conflict** (D2) — mitigated by decision gate; Option 1 costs some UX (handoff install) for a strictly cleaner supply chain and a *signed* manifest.
- **WebView RAM variance** across OSes; the `< 180 MB` active budget is measured, and virtualization + windowed cache are designed around it; if exceeded on macOS WKWebView the first lever is lowering overscan and the cache window.
- **Linux tray/Wayland** variability — AppIndicator absence handled by fallback; `alwaysOnTop` (drop basket) is compositor-dependent; Wayland + XWayland smoke on Fedora/Ubuntu runners from M2.1.
- **Installer size** — only a single Windows `ezdl-daemon.exe` measurement exists; combined-installer size is UNVERIFIED until M2.1.
- **Tooling churn** — Vite 8 / TS 6-vs-7 / npm major drift; pinned via `package-lock.json` + `engines`; weekly security-only updates.
- **Phase 1 contract gaps** G1–G5 require small additive daemon endpoints; blocking only for sidebar counts and rule/schedule editing, not for the core table.
