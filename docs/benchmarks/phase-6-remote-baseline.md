# Phase 6 Empirical Baseline — Remote Daemon, Auth & `ezdl --remote` (Milestones 6.1–6.2)

> **Status:** Milestone 6.1 (remote listener, API keys, sessions/CSRF, scope table, P4 proxy trust, P6 destination jail, non-HTTP resume, UDP tracker dual-stack fallback) and Milestone 6.2 (`ezdl --remote` HTTPS + WSS client, P7 `--pin-sha256`, spike `S6.5`). Later milestones (6.3–6.7) will append `apps/web`, `ezdl tui`, OCI image sizes, container `SIGTERM` timing, and WASM plugin metrics. All local paths are redacted.

---

## 1. Binary Sizes (`--profile dist`, `panic = "abort"`)

| Binary | Phase 5 (`M5.5`) | Phase 6 (`M6.1`) | Delta vs Phase 5 | Delta vs M6.1 Default | Budget |
| :--- | ---: | ---: | ---: | ---: | :--- |
| Linux x64 `ezdl-daemon` (default, CI `remote-ci`) | — | **`21,084,408 B`** (`21.08 MB`) | — | — | `<= 23,000,000 B` (**PASS**, `1.92 MB` headroom) |
| Linux x64 `ezdl-daemon` (`--features remote`, CI `remote-ci`) | — | **`21,727,864 B`** (`21.73 MB`) | — | **`+643,456 B`** (`+0.64 MB`) | Feature-gated (default OFF) |
| Windows x64 `ezdl-daemon.exe` (default, pre-`panic="abort"`) | `22,408,704 B` (`22.41 MB`) | `22,710,784 B` (`22.71 MB`) | `+302,080 B` (`+0.30 MB`) | — | — |
| Windows x64 `ezdl-daemon.exe` (`--features remote`, pre-`panic="abort"`) | — | `23,718,400 B` (`23.72 MB`) | — | `+1,007,616 B` (`+1.01 MB`) | Feature-gated (default OFF) |
| Linux x64 `ezdl` (released: remote client on, CI `remote-ci`) | — | **`5,969,072 B`** (`5.97 MB`) | — | `+3,542,080 B` vs thin | `<= 7,000,000 B` (**PASS**, `1.03 MB` headroom) |
| Linux x64 `ezdl` (`--no-default-features`, thin) | — | `2,426,992 B` (`2.43 MB`) | — | — | — |
| Windows x64 `ezdl.exe` (released: remote client on, `--profile dist`) | — | **`4,244,480 B`** (`4.24 MB`) | — | `+2,066,944 B` vs thin | `<= 7,000,000 B` (**PASS**, `2.76 MB` headroom) |
| Windows x64 `ezdl.exe` (`--no-default-features`, thin) | — | `2,177,536 B` (`2.18 MB`) | — | — | — |

- Adding `panic = "abort"` to `[profile.dist]` dropped Linux x64 default `ezdl-daemon` from `23,030,648 B` to **`21,084,408 B`** (`-1,946,240 B` / `-1.95 MB`, zero behavioral change).

- **Dependency-tree invariant (`x86_64-unknown-linux-gnu`, `-e normal,build`):** default `dm-daemon` matches `.github/ci/dm-daemon-default-crates.txt` (`370` crates, exact match; zero `rcgen`, `password-hash`, `phc`). Enabling `--features remote` adds only `password-hash v0.6.1` and `phc v0.6.1` (both already locked in `Cargo.lock`; `argon2 v0.6.0` was already present via `russh`).
- **Desktop installers & `Cargo.lock`:** zero new crates added to root `Cargo.lock`; zero changes to `apps/desktop/src-tauri` dependencies.

---

## 2. Spikes `S6.1`, `S6.2`, `S6.4`, `S6.5`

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

### 2.4 `S6.5` — Platform Verifier vs `--pin-sha256` UX (self-signed remote daemon)

Setup: `ezdl remote cert generate` (ECDSA P-256, `397` days) -> `ezdl-daemon --listen-remote 127.0.0.1:<port> --tls-cert … --tls-key …`; the client is `ezdl --remote https://127.0.0.1:<port>` with the key in `EZDL_REMOTE_TOKEN`. Output below is verbatim from the Windows x64 dev host (`<port>` redacted).

| # | Invocation | Result (stderr/stdout) | Exit |
| :-- | :--- | :--- | ---: |
| 1 | default trust (`rustls-platform-verifier`), self-signed server | `error: TLS handshake with 127.0.0.1:<port> failed: invalid peer certificate: UnknownIssuer` | `1` |
| 2 | `--pin-sha256 <wrong>` | `error: TLS handshake with 127.0.0.1:<port> failed: the server certificate does not match the pinned fingerprint (the server presented sha256:51bcfb0b…ca613b)` | `1` |
| 3 | `--pin-sha256 <fingerprint exactly as printed by cert generate, AA:BB:…>` | `ezdl-daemon v0.1.0 pid=29988 portable=true active=0 uptime=810ms` | `0` |
| 4 | `--pin-sha256 sha256:<64 lowercase hex>` | same success line | `0` |
| 5 | `--remote http://127.0.0.1:<port>` | `error: invalid remote URL: plaintext http:// is refused; \`--remote\` requires https://` (no socket opened) | `2` |
| 6 | key variable unset | `error: environment variable \`EZDL_REMOTE_TOKEN\` is not set or empty; export the remote API key in it (or choose another variable with --token-env <ENV_NAME>)` | `2` |
| 7 | pinned, `add http://127.0.0.1:9/x.bin --allow-private-network` | `error: API error (400 SsrfBlocked): SSRF policy blocked target address: blocked private/loopback/metadata IPv4 address 127.0.0.1` | `1` |

Findings:

- **The platform verifier is the right default, and its rejection of a self-signed certificate is unambiguous** (`UnknownIssuer`), but it does not tell the operator what to do next. The pinned path is therefore the documented remedy: `ezdl remote cert generate` prints the fingerprint in exactly the colon-separated form `--pin-sha256` accepts, so the copy-paste path is one step. A wrong pin names the fingerprint the server actually presented (public information) so a legitimate certificate rotation is diagnosable without a second tool.
- **A pin is not a skip-verify switch.** Beyond the fingerprint compare, the verifier enforces the validity window and verifies the handshake signature with the pinned certificate's key. Measured proofs (`crates/dm-ipc/tests/remote_client_tls.rs`): a live impersonator that serves the genuine pinned certificate but signs with an unrelated key is rejected on both TLS 1.3 and TLS 1.2; a real recorded handshake signature verifies, and flipping one bit of the signed transcript (or substituting another certificate's key) fails; an expired (`2000-01-01..2001-01-01`) and a not-yet-valid (`2998..2999`) certificate fail a live handshake even though their pins match; validity is inclusive at both boundaries (`now == not_before` and `now == not_after` pass, one second either side fails).
- **Windows** was measured above. **Linux/macOS:** `rustls-platform-verifier` uses the Security framework (macOS) and the system CA bundle via `rustls-native-certs` + `rustls-webpki` (Linux); a self-signed leaf is rejected as an unknown issuer on both, and the cross-platform CI job asserts the same failure class (`TLS handshake … failed`) on Ubuntu, but the exact rejection text was only captured on Windows in this milestone.
- **Footprint of the remote client:** the released `ezdl` (remote client on by default) grows by `+2.07 MB` on Windows x64 (`2.18 MB` -> `4.24 MB`) and `+3.54 MB` on Linux x64 (`2.43 MB` -> `5.97 MB`), both below the `7 MB` budget, and adds `28` crates to the Linux x64 tree (`117` -> `145` on a Windows host; the Linux CI host also resolves the build helper `pkg-config`, baseline `146`: `rustls`, `rustls-webpki`, `rustls-pki-types`, `rustls-platform-verifier`, `rustls-native-certs`, `tokio-rustls`, `aws-lc-rs`, `aws-lc-sys` and its build helpers `cc`/`cmake`/`dunce`/`jobserver`/`shlex`/`find-msvc-tools`, `subtle`, `zeroize`, `untrusted`, `openssl-probe` (a CA-directory locator, not OpenSSL), plus `rcgen`'s `pem`/`yasna`/`time`/`time-core`/`deranged`/`num-conv`/`powerfmt`, `base64`, `once_cell`). Zero `ring`, `openssl`, `openssl-sys`, `native-tls`, `reqwest`, `hyper-rustls` (the client drives the existing `hyper` HTTP/1.1 handshake over its own `tokio-rustls` stream), `rusqlite`, `axum`, `quinn` or `dm-core`/`dm-db`/`dm-net`/`dm-storage`/`dm-postproc`/`dm-protocols` on any of the six Tier-1 targets.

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

---

## 4. Milestone 6.2 Local Verification Summary (Windows x64 dev host)

| Gate | Result |
| :--- | :--- |
| `cargo fmt --all -- --check` | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` (default, `--features dm-daemon/remote,dm-cli/remote`, `dm-cli --no-default-features`, `dm-ipc --features remote-client`) | **PASS** |
| `cargo test --workspace --locked -j 1` (default) | **PASS** — `319` passed, `0` failed |
| `cargo test --workspace --locked -j 1 --features dm-daemon/remote,dm-cli/remote` (`EZDL_REQUIRE_REMOTE_E2E=1`) | **PASS** — `384` passed, `0` failed, `2` ignored (spikes `S6.1`/`S6.2`) |
| New M6.2 suites | `remote_client_tls` `9`, `remote_cli` `8` (live daemon, WSS watch), `dm-ipc` unit `+15` (`remote_tls` pin/DER/validity, `remote_client` URL/token, cookie, jail), `m61_remote_security` `+1` (live local-IPC revocation kills bearer cache **and** cookie session) |
| Desktop Frontend (`npm ci --ignore-scripts`, `svelte-check`, `eslint`, `vitest`, `vite build`, `size`, `security:tauri`) | **PASS** — `0/0` diagnostics, **`72/72` Vitest**, JS gzip `78,026 B`, CSS gzip `8,514 B` |
| Browser Extension (`vitest`, `check-extension-security.mjs`) | **PASS** — **`116/116` Vitest**, `R-1..R-14` clean |
| 6-target zero-banned / single-`h3 v0.0.9` / thin-client gate (`dm-cli` default **and** `--no-default-features`, workspace with remote features) | **PASS** — `dm-cli` `145` crates (`117` thin), default `dm-daemon` still the exact `370`-crate baseline |
| `apps/desktop/src-tauri` | `Cargo.lock`/`Cargo.toml` untouched (`cargo metadata --locked` clean) |
| `openspec validate --all --strict` | **`26 passed, 0 failed (26 items)`** |
