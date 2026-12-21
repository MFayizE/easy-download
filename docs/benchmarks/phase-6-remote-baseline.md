# Phase 6 Empirical Baseline — Remote Daemon & Auth (Milestone 6.1 Draft)

> **Status:** Milestone 6.1 draft (remote listener, API keys, sessions/CSRF, scope table, P4 proxy trust, P6 destination jail, non-HTTP resume, UDP tracker dual-stack fallback). Later milestones (6.2–6.7) will append `ezdl --remote`/`tui`, `apps/web`, OCI image sizes, container `SIGTERM` timing, and WASM plugin metrics. All local paths are redacted.

---

## 1. Binary Sizes (`--profile dist`, `panic = "abort"`)

| Binary | Phase 5 (`M5.5`) | Phase 6 (`M6.1`) | Delta vs Phase 5 | Delta vs M6.1 Default | Budget |
| :--- | ---: | ---: | ---: | ---: | :--- |
| Linux x64 `ezdl-daemon` (default, CI `remote-ci`) | — | **`21,084,408 B`** (`21.08 MB`) | — | — | `<= 23,000,000 B` (**PASS**, `1.92 MB` headroom) |
| Linux x64 `ezdl-daemon` (`--features remote`, CI `remote-ci`) | — | **`21,727,864 B`** (`21.73 MB`) | — | **`+643,456 B`** (`+0.64 MB`) | Feature-gated (default OFF) |
| Windows x64 `ezdl-daemon.exe` (default, pre-`panic="abort"`) | `22,408,704 B` (`22.41 MB`) | `22,710,784 B` (`22.71 MB`) | `+302,080 B` (`+0.30 MB`) | — | — |
| Windows x64 `ezdl-daemon.exe` (`--features remote`, pre-`panic="abort"`) | — | `23,718,400 B` (`23.72 MB`) | — | `+1,007,616 B` (`+1.01 MB`) | Feature-gated (default OFF) |

- Adding `panic = "abort"` to `[profile.dist]` dropped Linux x64 default `ezdl-daemon` from `23,030,648 B` to **`21,084,408 B`** (`-1,946,240 B` / `-1.95 MB`, zero behavioral change).

- **Dependency-tree invariant (`x86_64-unknown-linux-gnu`, `-e normal,build`):** default `dm-daemon` matches `.github/ci/dm-daemon-default-crates.txt` (`370` crates, exact match; zero `rcgen`, `password-hash`, `phc`). Enabling `--features remote` adds only `password-hash v0.6.1` and `phc v0.6.1` (both already locked in `Cargo.lock`; `argon2 v0.6.0` was already present via `russh`).
- **Desktop installers & `Cargo.lock`:** zero new crates added to root `Cargo.lock`; zero changes to `apps/desktop/src-tauri` dependencies.

---

## 2. Spikes `S6.1`, `S6.2`, `S6.4`

### 2.1 `S6.1` — Argon2id Calibration (`m = 19,456 KiB, t = 2, p = 1`)

Measured via `cargo test --locked --release -p dm-ipc --features remote --test remote_stack -j 1 -- --ignored --nocapture s61` on the Windows x64 dev host (`25` verifications, optimized release build):

| Metric | Value |
| :--- | ---: |
| Minimum | **`20.82 ms`** |
| Median | **`21.85 ms`** |
| Maximum | **`26.21 ms`** |
| Working memory per active hash | `19 MiB` (global `Semaphore(4)` bounds peak verifier RAM to `~76 MiB` under concurrent cache misses; `2 s` acquire timeout returns `503` without charging the caller's lockout bucket) |
| Note for ARM NAS-class hosts | Not directly benchmarked on ARM hardware in M6.1. OWASP minimum floor (`m = 19,456 KiB, t = 2, p = 1`) is kept intact; on single-board ARM CPUs expect roughly `2x–5x` per-hash latency (`~50–120 ms`), still well inside the `2 s` acquire timeout thanks to the 60 s verified-key cache (`<= 64` entries). |

### 2.2 `S6.2` — Remote-Enabled Daemon Idle Memory (`0` and `64` Sessions)

Measured via `cargo test --locked -p dm-daemon --features remote --test m61_remote_security -j 1 -- --ignored --nocapture s62` against the `--profile dist` `--features remote` `ezdl-daemon.exe` (`23,718,400 B`):

| State | Working Set / RSS (decimal MB) | Private Bytes | Budget | Result |
| :--- | ---: | ---: | :--- | :--- |
| `0` active sessions | **`13.15 MB`** | `3.16 MB` | `< 30 MB` | **PASS** |
| `64` active sessions (max capacity) | **`14.00 MB`** | `3.43 MB` | `< 30 MB` | **PASS** (`+0.85 MB` for 64 sessions) |

### 2.3 `S6.4` — `__Host-` `Secure` Cookie Behaviour Note

- Every login response emits `Set-Cookie: __Host-ezdl_session=<64-hex>; HttpOnly; Secure; SameSite=Strict; Path=/` (no `Domain` attribute).
- **Browser matrix (specification basis; full Playwright Chromium/Firefox verification runs in `M6.3` `S6.6`):**
  - **HTTPS (self-signed or CA-signed):** accepted by Chromium, Firefox, and Safari once the certificate is trusted.
  - **Plaintext loopback (`http://127.0.0.1` / `http://localhost`):** Chromium and Firefox treat loopback as potentially trustworthy origins for `Secure` cookies, while Safari has historically rejected `Secure` cookies over `http://`. Because `ezdl-daemon` disables cookie login completely on plaintext listeners (unless behind `--trust-proxy` with `X-Forwarded-Proto: https`), remote browser login always runs over HTTPS in production, avoiding the Safari quirk.

---

## 3. Milestone 6.1 Local Verification Summary

| Gate | Result |
| :--- | :--- |
| `cargo fmt --all -- --check` | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` (default & `--features dm-daemon/remote,dm-cli/remote`) | **PASS** |
| `cargo test --workspace --locked` (default) | **PASS** |
| Remote feature tests (`dm-ipc --lib` 36, `remote_stack` 12, `m61_remote_security` 9 + S6.2 spike, `m61_resume` 8, `m61_no_default_sockets` 2, `dm-cli` 2, protocol resume/dual-stack tests) | **PASS** |
| Desktop Frontend (`npm ci --ignore-scripts`, `svelte-check`, `eslint`, `vitest`, `vite build`, `size`, `security:tauri`) | **PASS** — `0/0` diagnostics, **`72/72` Vitest**, JS gzip **`78,026 B`** (`<= 120,000 B`), CSS gzip **`8,514 B`** (`<= 20,000 B`) |
| Browser Extension (`vitest`, `check-extension-security.mjs`) | **PASS** — **`116/116` Vitest**, `R-1..R-14` clean |
| 6-Target zero-banned / single-`h3 v0.0.9` / thin-client gate (default & `--features remote`, root & `ezdl-desktop`) | **PASS** |
| `openspec validate --all --strict` | **`26 passed, 0 failed (26 items)`** |
| `cargo-fuzz` targets (`15` total, incl. `fuzz_remote_auth_header`, `fuzz_cookie_header`) | Verified compiling in CI `Fuzz Targets Build Check` |
