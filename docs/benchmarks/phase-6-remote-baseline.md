# Phase 6 Empirical Baseline — Remote Daemon, Auth, `ezdl --remote`, Web UI, TUI, Container & WASM Plugins (Milestones 6.1–6.7)

> **Status:** Milestone 6.1 (remote listener, API keys, sessions/CSRF, scope table, P4 proxy trust, P6 destination jail, non-HTTP resume, UDP tracker dual-stack fallback) Milestone 6.2 (`ezdl --remote` HTTPS + WSS client, P7 `--pin-sha256`, spike `S6.5`) Milestone 6.3 (`apps/web` embedded Web UI, peers view, spike `S6.6`) and Milestone 6.4 (`ezdl tui`, `ezdl peers`, terminal-escape sanitizer, spike `S6.7`). Milestone 6.5 (OCI image + systemd units, spike `S6.8`). Milestone 6.6 (sandboxed WASM plugins, spikes `S6.10` / `S6.11`). Milestone 6.7 (Phase 6 exit: hardening, native `arm64` container `S6.9`, release dry run; summary and deferred list in §9). All local paths are redacted.

---

## 1. Binary Sizes (`--profile dist`, `panic = "abort"`)

| Binary | Phase 5 (`M5.5`) | Phase 6 (`M6.1`) | Delta vs Phase 5 | Delta vs M6.1 Default | Budget |
| :--- | ---: | ---: | ---: | ---: | :--- |
| Linux x64 `ezdl-daemon` (default, CI `remote-ci`) | — | **`21,084,408 B`** (`21.08 MB`) | — | — | `<= 23,000,000 B` (**PASS**, `1.92 MB` headroom) |
| Linux x64 `ezdl-daemon` (`--features remote`, CI `remote-ci`) | — | **`21,727,864 B`** (`21.73 MB`) | — | **`+643,456 B`** (`+0.64 MB`) | Feature-gated (default OFF) |
| Windows x64 `ezdl-daemon.exe` (default, pre-`panic="abort"`) | `22,408,704 B` (`22.41 MB`) | `22,710,784 B` (`22.71 MB`) | `+302,080 B` (`+0.30 MB`) | — | — |
| Windows x64 `ezdl-daemon.exe` (`--features remote`, pre-`panic="abort"`) | — | `23,718,400 B` (`23.72 MB`) | — | `+1,007,616 B` (`+1.01 MB`) | Feature-gated (default OFF) |
| Linux x64 `ezdl-daemon` (`--features remote,web-ui`, CI `remote-ci`) | — | **`21,903,864 B`** (`21.90 MB`) | — | `+140,800 B` vs remote (the embedded `apps/web` build) | `<= 24,000,000 B` (M6.3) |
| Linux x64 `ezdl` (**M6.4** released: `remote + tui`, CI `remote-ci`) | — | **`6,628,688 B`** (`6.63 MB`) | — | `+657,984 B` vs M6.3 (`ratatui` + `crossterm` + the TUI) | `<= 8,000,000 B` (M6.4) |
| Linux x64 `ezdl` (M6.4 thin, `--no-default-features`) | — | `2,462,216 B` | — | — | `0` `ratatui` / `crossterm` strings |
| Windows x64 `ezdl.exe` (**M6.4** released: `remote + tui`, `--profile dist`) | — | **`4,829,696 B`** (`4.83 MB`) | — | `+585,216 B` vs M6.2/6.3 | `<= 8,000,000 B` (**PASS**, `3.17 MB` headroom) |
| Windows x64 `ezdl.exe` (M6.4 thin, `--no-default-features`) | — | `2,210,304 B` (`2.21 MB`) | — | `+32,768 B` vs M6.2 (`ezdl peers`, shared sanitizer) | — |
| Linux x64 `ezdl` (M6.2/6.3: remote client on, CI `remote-ci`) | — | **`5,969,072 B`** (`5.97 MB`) | — | `+3,542,080 B` vs thin | `<= 7,000,000 B` (**PASS**, `1.03 MB` headroom) |
| Linux x64 `ezdl` (`--no-default-features`, thin) | — | `2,426,992 B` (`2.43 MB`) | — | — | — |
| Windows x64 `ezdl.exe` (released: remote client on, `--profile dist`) | — | **`4,244,480 B`** (`4.24 MB`) | — | `+2,066,944 B` vs thin | `<= 7,000,000 B` (**PASS**, `2.76 MB` headroom) |
| Windows x64 `ezdl.exe` (`--no-default-features`, thin) | — | `2,177,536 B` (`2.18 MB`) | — | — | — |

- **M6.3 CI re-measurement (Linux x64, `remote-ci`, `--profile dist`):** default `ezdl-daemon` **`21,118,968 B`** (`+34,304 B` vs M6.1: peers endpoint + live torrent snapshot; still `<= 23,000,000 B`), `--features remote` `21,763,064 B`, `--features remote,web-ui` **`21,903,864 B`** (`<= 24,000,000 B`, `2.10 MB` headroom), released `ezdl` `5,970,704 B`, thin `ezdl` `2,426,976 B`.
- Adding `panic = "abort"` to `[profile.dist]` dropped Linux x64 default `ezdl-daemon` from `23,030,648 B` to **`21,084,408 B`** (`-1,946,240 B` / `-1.95 MB`, zero behavioral change).

- **Dependency-tree invariant (`x86_64-unknown-linux-gnu`, `-e normal,build`):** default `dm-daemon` matches `.github/ci/dm-daemon-default-crates.txt` (`370` crates, exact match; zero `rcgen`, `password-hash`, `phc`). Enabling `--features remote` adds only `password-hash v0.6.1` and `phc v0.6.1` (both already locked in `Cargo.lock`; `argon2 v0.6.0` was already present via `russh`).
- **Desktop installers & `Cargo.lock`:** zero new crates added to root `Cargo.lock`; zero changes to `apps/desktop/src-tauri` dependencies.

---

## 2. Spikes `S6.1`, `S6.2`, `S6.4`, `S6.5`, `S6.6`, `S6.7`, `S6.8`, `S6.9`, `S6.10`, `S6.11`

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

### 2.5 `S6.6` — Playwright Chromium + Firefox: cookie, CSP, CSRF and live WSS against the real daemon

Setup (`apps/web/e2e/run.mjs`): `ezdl remote cert generate` -> `ezdl-daemon --features remote,web-ui --listen-remote 127.0.0.1:<port> --public-origin https://localhost:<port>` with one `control` and one `read` key; Playwright `1.66.1`, Chromium and Firefox, `ignoreHTTPSErrors: true` **only** in the test browser context (ephemeral self-signed certificate). Output below is verbatim from the Windows x64 dev host; the CI `web-e2e` job repeated all `22` tests on Ubuntu (`22 passed`, CI run `50839370346`) with identical cookie attributes, `0` CSP violations and `6` CSRF-carrying state-changing requests per browser.

| Assertion (`apps/web/e2e/web.spec.mjs`) | Chromium | Firefox |
| :--- | :--- | :--- |
| Shell served with the locked CSP + `nosniff` + `Referrer-Policy: no-referrer` + `COOP: same-origin` + `Cache-Control: no-store`; zero CSP violations / page errors while signing in | **PASS** (`CSP enforced, 0 violations`) | **PASS** (`CSP enforced, 0 violations`) |
| `__Host-ezdl_session`: `HttpOnly=true`, `Secure=true`, `SameSite=Strict`, `Path=/`, host-only (`domain=localhost`, no leading dot) | **PASS** | **PASS** |
| `localStorage.length === 0`, `sessionStorage.length === 0`, `document.cookie === ""`, API key absent from the DOM | **PASS** | **PASS** |
| Wrong key: guidance shown, no session cookie | **PASS** | **PASS** |
| Add (paused) -> Resume (`POST` `204`; row leaves `Paused` without reload) -> Remove (`DELETE` `204`); a second paused download -> Cancel (`204`, row shows `Cancelled`) -> Remove; WebSocket `wss://localhost:<port>/v1/events?interval_ms=250` opened and `live` | **PASS** — `6 state-changing requests all carried X-EZDL-CSRF` | **PASS** — `6 state-changing requests all carried X-EZDL-CSRF` |
| `read` key: list visible, no Add / Settings controls (`view only`) | **PASS** | **PASS** |
| Logout: UI returns to login, cookie removed, replaying the old cookie ⇒ `401` | **PASS** | **PASS** |
| Missing or wrong `X-EZDL-CSRF` on a state-changing request ⇒ `403` | **PASS** | **PASS** |
| Foreign / missing `Origin` on `POST /v1/auth/session` (login CSRF) ⇒ `403` | **PASS** | **PASS** |
| Foreign-`Origin` WebSocket upgrade with a valid session cookie ⇒ `403` | **PASS** | **PASS** |
| `GET /v1/downloads/{id}/peers` over HTTPS: HTTP download ⇒ `is_torrent:false`; torrent ⇒ `peers: []`, `peers_redacted: true`, no `ip:port` anywhere in the body, webseeds by host only; unknown id ⇒ `404` | **PASS** | **PASS** |
| Peers tab in the UI states that addresses are visible to local clients only | **PASS** | **PASS** |
| **Total** | **11/11** | **11/11** |

Findings:

- **No browser divergence.** Chromium and Firefox accepted the `__Host-` + `Secure` + `SameSite=Strict` cookie over HTTPS with a self-signed certificate (test context), reported the same attributes, and enforced the same CSP without a violation. This closes the `S6.4` specification-basis note with measured behaviour for both engines; Safari was not measured.
- **Inline styles.** The only inline-style use is Svelte's `style=` attributes (progress bar width, virtual-row transform), covered by `style-src-attr 'unsafe-inline'`; no inline `<style>` or `<script>` exists, so `style-src 'self'` / `script-src 'self'` hold without hashes or nonces.
- **Reload semantics.** The CSRF value lives only in JS memory, so a page reload returns to the login screen (the cookie alone cannot state-change). This is by design, not a defect.

### 2.6 `apps/web` bundle, reproducibility and embedded size (M6.3)

| Metric | Measured | Budget |
| :--- | ---: | :--- |
| JS gzip (`assets/index-<hash>.js`, `124,535 B` raw) | **`41,619 B`** | `<= 120,000 B` |
| CSS gzip (`assets/style-<hash>.css`, `12,641 B` raw) | **`3,077 B`** | `<= 20,000 B` |
| Embedded raw assets (`index.html` + JS + CSS + `favicon.svg`) | **`137,904 B`** | `<= 400,000 B` |
| Runtime dependencies | `1` (`@tanstack/svelte-virtual 3.14.4`) | — |
| Build reproducibility (`scripts/hash-dist.mjs`, three builds incl. one after `rm -rf dist`) | identical `7e22a0e1549a700d004de9df70901b9ada65e9f291b54b0b55a48cfa591e3476` (the same hash was produced on the Windows dev host and on the Ubuntu CI runner) | identical SHA-256 |
| New Rust crates for embedding | `0` (`include_bytes!` table from `crates/dm-ipc/build.rs`, std only) | `0` |
| `cargo tree -p dm-daemon --features remote,web-ui` vs `--features remote` | identical (`372` crates; default stays the `370`-crate baseline) | no additions |

### 2.7 `S6.7` — `ezdl tui`: size, idle memory, terminal behaviour and the escape-sanitization proof

**Crates (Step Zero, verified on crates.io before any code):** `ratatui 0.30.2` (`MIT`, `rust-version 1.88`, not yanked) with `default-features = false, features = ["crossterm_0_29"]` and `crossterm 0.29.0` (`MIT`, `rust-version 1.63`, not yanked) with `default-features = false, features = ["events", "windows"]`. Dropping ratatui's `underline-color` / `layout-cache` defaults keeps its *weak* optional backends (`termwiz`, `termina`, and their `WTFPL` / `Unicode-DFS-2016` licensed dependencies `terminfo`, `wezterm-bidi`) out of `Cargo.lock`. **`Cargo.lock` gains `41` registry packages** (`allocator-api2 approx by_address castaway compact_str convert_case crossterm crossterm_winapi darling{,_core,_macro} derive_more{,-impl} document-features ident_case indoc instability itertools kasuari line-clipping litrs lru num_threads palette{,_derive,_math} ratatui{,-core,-crossterm,-widgets} signal-hook{,-mio} static_assertions strum{,_macros} unicode-segmentation unicode-truncate unicode-width winapi{,-i686-pc-windows-gnu,-x86_64-pc-windows-gnu}`); **all `41` are `MIT` / `Apache-2.0` / `Unicode-3.0` class** (every SPDX expression satisfies the `deny.toml` allow-list); an OSV batch query of all `41` locked versions returns **`0` advisories** (`cargo audit --deny warnings` and `cargo deny check` are the CI authority: both run with no ignore entries); zero `ring`, `openssl`, `reqwest`, `native-tls` additions. The Linux x64 `dm-cli` tree grows by `44` crates (`146` -> `190` in `.github/ci/dm-cli-default-crates.txt`); the thin build, the default daemon (`370` crates), `dm-ipc`, `dm-core`, `dm-native-host`, `dm-db`, `dm-net`, `dm-storage`, `dm-postproc`, `dm-protocols`, `dm-protocol`, `dm-platform` and `ezdl-desktop` contain **no** `ratatui` / `crossterm` on any of the six Tier-1 targets.

| Metric | Measured | Budget |
| :--- | ---: | :--- |
| Windows x64 `ezdl.exe` `--profile dist`, `remote + tui` | **`4,829,696 B`** | `<= 8,000,000 B` |
| Windows x64 `ezdl.exe` `--profile dist`, thin (`--no-default-features`) | `2,210,304 B` | — |
| Linux x64 `ezdl` `--profile dist`, `remote + tui` (CI `remote-ci`) | **`6,628,688 B`** (`1.37 MB` headroom) | `<= 8,000,000 B` |
| Linux x64 `ezdl` `--profile dist`, thin (CI `remote-ci`) | `2,462,216 B` | `ratatui`/`crossterm` strings: `0` |
| Default `ezdl-daemon` Linux x64 (CI) | `21,118,968 B` (unchanged vs M6.3) | `<= 23,000,000 B`, `370` crates |
| TUI idle memory, Windows x64 (`ezdl tui` against a local daemon, real console, `8 s` and `13 s` after start) | working set **`8.95 MB`**, private bytes **`2.59 MB`** (unchanged between samples) | — |

**Terminal behaviour.** Measured: `ezdl tui` starts in a real Windows console (conhost, a hidden console process created with `Start-Process`), stays up and idle at the figures above, and is killed cleanly. A real Linux pseudo-terminal is exercised in CI by `tui_in_a_real_pty_enters_and_leaves_the_alternate_screen_and_quits_on_q` (`script`): the output contains `ESC[?1049h`, the drawn `EASY DOWNLOAD` header and, after `q`, `ESC[?1049l` as the last alternate-screen toggle, with exit code `0` (terminal restored). The Linux pty test passed in CI (run `50862199660`; the first CI attempt exposed a race in the test itself - the single `q` was typed before the UI had entered raw mode - and the test now waits for the first draw and re-sends `q` until the process exits). **Not measured in this milestone:** Windows Terminal and an interactive `xterm` session (no such host in the build environment); `crossterm` documents both. Without a TTY the command exits `2` before connecting and writes no byte to stdout (`tui_refuses_to_run_without_a_terminal_and_emits_no_escape_bytes`).

**Escape-sanitization proof (`T40`).** `crates/dm-cli/tests/tui_tests.rs` seeds hostile rows whose file name, URL, final URL, destination, category, tags, notes, error text, web-seed host, peer address, notice and remote host each carry `OSC 52` (`ESC ] 52 ; c ; cHduZWQ= BEL`), an `OSC 8` hyperlink to a phishing URL, `CSI 2J` + `CSI H`, a C1 `U+009B 31m`, `NUL`, `BEL`, `BS`, `DEL` and the bidi override `U+202E`; the full UI (table, details + peers pane, Help, Add, Search and Delete-confirm overlays, search results, empty list) is rendered onto `TestBackend::new(120, 36)` and `TestBackend::new(80, 24)` for both a local and a remote origin, and **every cell** of `backend.buffer()` is inspected: `0` control characters (`char::is_control`: ESC, BEL, C0, DEL, C1) and `0` bidi controls, and none of the removed payloads (`cHduZWQ`, the phishing host) survives anywhere on screen. Five `proptest` properties (`512` cases each) prove the same for ARBITRARY strings, for strings dense in escape introducers / terminators, for every OSC terminator (`BEL`, `ESC \`, `U+009C`), for arbitrary CSI parameter / intermediate / final bytes, and that ordinary text is preserved byte-for-byte; `sanitize_terminal_text` is also idempotent and bounded (`4096` bytes).

### 2.8 `S6.8` — Distroless container: size, identity, no shell, hardened runtime, idle memory, `SIGTERM`

Image: `docker/Dockerfile` (3 stages) -> `gcr.io/distroless/cc-debian13:nonroot`. Digests were resolved live from the registries on 2026-12-21 (multi-arch **index** digests, so one pin serves `linux/amd64` and `linux/arm64`):

| Base image | Pinned digest | Platforms |
| :--- | :--- | :--- |
| `node:22-bookworm-slim` | `sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e` | amd64, arm64/v8, ... |
| `rust:1.100-bookworm` (`rustc 1.100.1`) | `sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d` | amd64, arm64/v8, ... |
| `gcr.io/distroless/cc-debian13:nonroot` | `sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd` | amd64, arm64/v8, arm/v7, s390x, ppc64le, riscv64 |

Every Action added in this milestone is pinned by its 40-character commit SHA, each resolved with `gh api` from the project's latest release tag: `docker/setup-buildx-action` `v4.4.1` `f87e5991...`, `docker/build-push-action` `v7.4.0` `c3c9e263...`, `docker/setup-qemu-action` `v4.4.0` `99012661...`, `docker/login-action` `v4.8.0` `8aa5831f...`, `docker/metadata-action` `v6.2.0` `dc802804...` (`actions/attest` `v4.2.2` `1e69f48a...` was already pinned in `release.yml`).

**glibc compatibility (S6.3).** The distroless runtime is Debian 13 (`libstdc++ 6.0.33`, glibc 2.41, `etc/ssl/certs/ca-certificates.crt` present, `/etc/passwd` has `nonroot:65532`, no `/bin/sh`). The Debian 12 builder (glibc 2.36) links `ezdl-daemon` and `ezdl` against `libc.so.6`, `libm.so.6`, `libgcc_s.so.1` only and the highest `GLIBC_` symbol version they need is **`2.34`** (measured in the build stage, which fails the build on any other shared library or any symbol above 2.41). Forward compatibility therefore holds on `amd64` and `arm64`; the `arm64` runtime base carries `libc.so.6` and `ld-linux-aarch64.so.1` (inspected). Since M6.7 `container-ci` builds and smoke-tests the image natively on both architectures (`S6.9`, §2.11). The published multi-arch image is built by the release job (`publish-oci`, `arm64` under QEMU) on version tags only.

CI `container-ci`, `linux/amd64`. The rows below are from the M6.5 run `50879365961` except the image size, which was re-measured at M6.7:

| Measurement | Value | Budget |
| :--- | :--- | :--- |
| Image size (uncompressed, sum of file sizes, CI run `51025124622`) | **`52,115,224 B`** (`52.1 MB`) | `<= 60,000,000 B` |
| `Config.User` | **`65532:65532`** | `65532:65532` |
| `docker run --entrypoint /bin/sh` | fails: `OCI runtime create failed ... exec: "/bin/sh": stat /bin/sh: no such file or directory` (also no `/bin/bash`, `/busybox/sh`, `/usr/bin/sh`) | no shell |
| Secret-looking text in `docker image inspect` / `docker history --no-trunc` | none | none |
| Container flags | `--read-only --cap-drop=ALL --security-opt=no-new-privileges:true --tmpfs /tmp:size=64m,noexec,nosuid,nodev --user 65532:65532 --pids-limit 256 --memory 512m` | — |
| Docker `HEALTHCHECK` (exec form, `ezdl daemon status` over the local socket) | **`healthy`** | healthy |
| `docker exec ezdl /usr/local/bin/ezdl --portable /data --no-autostart daemon status` | exit `0` | `0` |
| `GET /` (embedded Web UI over HTTPS) | `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'` + `nosniff` | exact locked CSP |
| `GET /v1/health` anonymous / with the bootstrapped `control` Bearer key | **`401` / `200`** | `401` / `200` |
| Idle container memory (`docker stats --no-stream`, 5 s after readiness) | **`22.68 MiB`** (`23,781,703 B`) | `< 30 MiB` |
| `docker kill --signal=TERM` -> `docker wait` | exit code **`0`** after **`114 ms`** | `0` in `< 1 s` (hard limit `2 s`) |
| `systemd-analyze verify` (both units) / `systemd-analyze security --offline` of `ezdl-daemon.service` | both parse / exposure level **`1.7` (OK)** | verify clean / `<= 3.0` |

A first CI attempt of this job measured `22.36 MiB` and `137 ms`; the container-level figures are consistent across runs. On the Windows x64 dev host (Docker Desktop, WSL2) the image reported idle `2.84 MiB` (the Docker Desktop VM does not charge the page cache of the bind-mounted layers the way the CI cgroup does), `SIGTERM` exit `0` in `960 ms`, `/bin/sh` absent, and `GET /` / bearer `/v1/health` / `docker exec ezdl remote key list` all as above - the full build-and-run loop (`docker build`, certificate in a volume, offline key bootstrap through `--entrypoint /usr/local/bin/ezdl-daemon`, hardened run) was exercised locally before CI.

**Correction (M6.7).** M6.5 and M6.6 reported the image as `21.3 MB` uncompressed. That figure was `docker image inspect .Size` on a runner using the containerd image store, where `.Size` is the **compressed** size. The same field on the `overlay2` `arm64` runner reported `58,733,863 B`. The `<= 60,000,000 B` gate now sums the file sizes of the exported root filesystem, which does not depend on the storage driver.

**Not measured:** a vulnerability scanner pass over the image (`trivy`/`grype` class; the distroless base and the dependency audit gates are the current controls), and a live `release.yml` tag publish (the image job is tag-only; the `workflow_dispatch` dry run skips it by design, so no image digest exists yet).

---

### 2.9 `S6.10` — `wasmi 2.0.6` plugin host: size, invocation latency, fuel trap

Windows 11 x64, Intel i5-9300H. Reproduce with `cargo test --release -p dm-plugins --test spike_s610 -- --ignored --nocapture --test-threads=1`. These are measurements, not gates.

| Measurement | Result |
| :--- | :--- |
| `ezdl-plugin-host.exe` (`--profile dist`) | `1,297,408 B` (`1.30 MB`). Linux x64 is gated at `<= 4,000,000 B` and printed by CI job `plugins-ci` |
| Cold invocation: registry re-verify, spawn, compile, run, reap (`example-post-hook`, `n = 20`) | min `22.8 ms`, median `28.8 ms`, max `305.9 ms` |
| Infinite loop to `FuelExhausted` at the default `50,000,000` fuel (in-process, includes compile, `n = 10`) | min `110.6 ms`, median `117.2 ms`, max `122.4 ms` |

- The hostile test `infinite_loop_traps_on_fuel_exhaustion_quickly` asserts `< 100 ms` with a `2,000,000` fuel budget. At the default budget the trap takes about `117 ms` on this machine.
- `portable-dispatch` is required: without a dispatch feature, long guest loops overflowed the native stack.
- No `wasmtime` comparison was run; M6.6 fixes `wasmi`.
- M6.7 CI (run `51025124622`, Linux x64): `ezdl-plugin-host` `1,593,808 B` (`<= 4,000,000 B`).

### 2.10 `S6.11` — Containment: memory bomb and watchdog

| Measurement | Result |
| :--- | :--- |
| Host peak working set, trivial module (`n = 10`) | median `5,074,944 B` (`5.07 MB`) |
| Host peak working set, module that grows to the `32 MiB` cap and writes every byte (`n = 10`) | median `38,207,488 B` (`38.21 MB`), max `38,215,680 B` |
| Watchdog overshoot past an injected `150 ms` deadline, including process-tree kill and reap (`n = 10`) | min `4.7 ms`, median `18.0 ms`, max `20.2 ms` |

- The default watchdog is `30 s`. The hostile suite checks that no host process survives it.
- The limits are the `wasmi` store limiter, fuel, and the parent's watchdog. No OS memory or CPU quota (Job Object limit, `rlimit`, `seccomp`) is applied to the host process.

### 2.11 `S6.9` — Native `linux/arm64` container

`container-ci` is a two-runner matrix (`ubuntu-latest`, `ubuntu-24.04-arm`); each runner builds its own image and runs the same hardened checks as `S6.8`. CI run `51025124622` (commit `afffd6c`):

| Measurement | `linux/amd64` | `linux/arm64` | Budget |
| :--- | ---: | ---: | :--- |
| Runner / image architecture | `x86_64` / `amd64` | `aarch64` / `arm64` | match |
| Image size (sum of file sizes) | `52,115,224 B` | `58,733,577 B` (`1.27 MB` headroom) | `<= 60,000,000 B` |
| `Config.User` / shell | `65532:65532` / none | `65532:65532` / none | — |
| `HEALTHCHECK` | healthy | healthy | healthy |
| `/v1/health` anonymous / Bearer | `401` / `200` | `401` / `200` | `401` / `200` |
| Idle container memory | `22.54 MiB` | `22.49 MiB` | `< 30 MiB` |
| `SIGTERM` to exit `0` | `126 ms` | `96 ms` | `< 2 s` |

`systemd-analyze` runs on the `amd64` runner only (exposure level `1.7`). The remote-enabled image therefore meets the same hardened contract on both published architectures; `arm64` size headroom is small.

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

---

## 5. Milestone 6.3 Local Verification Summary (Windows x64 dev host)

| Gate | Result |
| :--- | :--- |
| `cargo fmt --all -- --check` | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` (default; `--features dm-daemon/remote,dm-cli/remote,dm-daemon/web-ui`; `dm-cli --no-default-features`) | **PASS** |
| `cargo test --workspace --locked -j 1` (default) | **PASS** — `322` passed, `0` failed |
| `cargo test --workspace --locked -j 1 --features dm-daemon/web-ui,dm-cli/remote` (`EZDL_REQUIRE_REMOTE_E2E=1`) | **PASS** — `396` passed, `0` failed, `2` ignored (spikes) |
| New M6.3 Rust suites | `web_ui` `6`, `remote_stack` `+2` (peers redaction, default build serves no UI), `m61_remote_security` `+1`, `torrent_webseed` `+2` (live peer/webseed snapshot, host-only), `dm-protocol` `+1`, `remote_client_tls` `+1` (30 s RPC timeout) |
| `apps/web`: `svelte-check`, `eslint`, `vitest`, `vite build`, `size`, `security` (`W-1..W-9`), `tokens:parity`, `npm audit` | **PASS** — `0/0` diagnostics, **`35/35` Vitest** (incl. every `W-*` negative fixture), `npm audit` `0` vulnerabilities |
| Playwright (`apps/web/e2e`), Chromium + Firefox | **PASS** — `22/22` (`11` per browser) |
| Desktop Frontend | **PASS** — `0/0` diagnostics, **`73/73` Vitest**, JS gzip `78,536 B`, CSS gzip `8,514 B`; `security:tauri` clean; `capabilities/drop-basket.json` untouched |
| Desktop Rust (`apps/desktop/src-tauri`: fmt, clippy `-D warnings`, tests incl. `secret_leak`) | **PASS** — fmt, clippy, `49`+`4`+`9` tests incl. `secret_leak` (new `get_download_peers` command covered) |
| Browser Extension | **PASS** — **`116/116` Vitest**, `R-1..R-14` clean |
| 6-target zero-banned / single-`h3 v0.0.9` / thin-client gate (default and `--features dm-daemon/remote,dm-daemon/web-ui,dm-cli/remote`) | **PASS** — default daemon tree still the exact `370`-crate baseline; `web-ui` adds no crate |
| `openspec validate --all --strict` | **`26 passed, 0 failed (26 items)`** |

---

## 6. Milestone 6.4 Local Verification Summary (Windows x64 dev host)

| Gate | Result |
| :--- | :--- |
| `cargo fmt --all -- --check` | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` (default; `--features dm-daemon/remote,dm-cli/remote,dm-daemon/web-ui`; `dm-cli --no-default-features`; `dm-cli --no-default-features --features tui`) | **PASS** |
| `cargo test --workspace --locked -j 1` (default) | **PASS** — `355` passed, `0` failed |
| `cargo test --workspace --locked -j 1 --features dm-daemon/web-ui,dm-cli/remote` (`EZDL_REQUIRE_REMOTE_E2E=1`) | **PASS** — `429` passed, `0` failed, `2` ignored (spikes) |
| New M6.4 suites (`dm-cli`) | `tui_tests` `23` (`TestBackend` hostile-cell proof at both sizes, every overlay, degenerate sizes, key/modal state machine, live-event patching, non-TTY exit `2`, `ezdl peers` local + `--remote` pinned, TUI data path local + `--remote`, `5` proptest properties, Linux pty), `tui::sanitize` `10` + `tui::app` `1` unit tests |
| 6-target zero-banned / single-`h3 v0.0.9` / thin-client / no-TUI-leak gate (default and `remote + web-ui`) | **PASS** — `dm-cli` released tree has `ratatui`/`crossterm`, thin tree has none, no TUI crate in any other package on six targets; default daemon still the exact `370`-crate baseline; single `h3 v0.0.9`; `0` banned crates |
| `openspec validate --all --strict` | **`26 passed, 0 failed (26 items)`** |

---

## 7. Milestone 6.5 Verification Summary

| Gate | Result |
| :--- | :--- |
| `Cargo.lock` | **unchanged** (`0` new crates); default `ezdl-daemon` `370` crates / `21,118,968 B`, `dm-cli` `190` crates unchanged (no Rust change in this milestone) |
| CI `container-ci` (new, job `25/25`) | **PASS** (policy lint, build, size/user/no-shell/no-secret, hardened live E2E, systemd) |
| `openspec validate --all --strict` | **`26 passed, 0 failed (26 items)`** |
| `release.yml` `workflow_dispatch` `dry_run: true` | **PASS** - run `50876915586` on `01450ee`: security gate, six platform builds, extension zips and checksums/attestation all green; `publish-oci` and the draft release **skipped** as designed (tag pushes only) |

---

## 8. Milestone 6.6 Verification Summary (Windows x64 dev host)

| Gate | Result |
| :--- | :--- |
| `cargo fmt --all -- --check` | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` (default; `dm-daemon/web-ui`; `dm-daemon/plugins`; `remote + web-ui + plugins`; `dm-cli --no-default-features` with and without `tui`) | **PASS** |
| `cargo test --workspace` (default; `dm-daemon/web-ui`; `dm-daemon/plugins`) | **PASS** — `0` failed in each |
| `cargo test --workspace --features dm-daemon/web-ui,dm-cli/remote` (`EZDL_REQUIRE_REMOTE_E2E=1`) | **PASS** — `472` passed, `0` failed, `5` ignored (spikes) |
| `apps/web`, `apps/extension`, `apps/desktop` check, lint, test, build and security scripts | **PASS** — `35`, `116` and `73` Vitest tests |
| Desktop Rust (`apps/desktop/src-tauri`: fmt, clippy `-D warnings`, tests) | **PASS** — `49` + `4` + `9` tests |
| Fuzz targets (`cargo check --manifest-path fuzz/Cargo.toml --bins`) | **PASS** — `17` targets |
| 6-target boundary gate | **PASS** — default `ezdl-daemon` is the exact `370`-crate baseline; no `wasmi` / `dm-plugins` in default builds; `0` banned crates with `plugins` |
| `cargo audit --deny warnings`, `cargo deny check`, Linux x64 host size | CI only (not installed locally) |

---

## 9. Milestone 6.7 — Phase 6 Exit

**Final code commit `afffd6c`.** CI run `51025124622`: `27/27` jobs green (attempt 2; in attempt 1 GitHub never assigned a runner to one `macos-15` job). `release.yml` `workflow_dispatch` `dry_run=true` run `51025122257`: security gate, extension zips, six platform builds, checksums and `actions/attest` SLSA provenance (`22` subjects) green; OCI publish and draft release skipped (tag pushes only). No `MINISIGN_SECRET_KEY` is configured, so the dry run produced no minisign signature.

**Architect Phase 6 exit sign-off: 2026-12-22, 10/10**, on CI run `51030966685` (commit `0a44ade`, `27/27`) and release dry run `51025122257`. Rulings: the installer wording "must not grow by more than `0.05 MB`", the stricter remote access and the uncompressed image sizes are approved; `publish-oci` keeps building `arm64` under QEMU (`OQ-6.9`); a production minisign key is to be provisioned before `v1.0.0`; the limits in §9.5 are accepted.

### 9.1 Hardening added at M6.7

| Area | Change |
| :--- | :--- |
| Plugin network | Plugin fetches use the daemon's shared transport: DoH, NIC binding and the fail-closed VPN kill-switch apply |
| Plugin containment | A capability violation kills the host at once; oversized responses are drained; the host binary is never looked up on `PATH` |
| Plugin features | `ezdl plugin extract` (local-only); `post_hook` gets the verified `sha256` and only with `read_completed_metadata` |
| Remote jail / SSRF | Found by the verification pass: media file-name escape, media and proxy SSRF, `ftp(s)` sending the vault password to a named host, torrent LAN peers; all refused. Media routes raised to `admin` |
| Remote auth | A key revoked during its own verification is no longer cached or given a session |
| Remote actions on existing jobs | A remote refresh carries no stored headers, referrer, proxy or private-network opt-in; refresh, extract, partial and file deletion need the job's files inside the root; `ftp`, `ftps`, `sftp`, `s3`, `hf`, `gh` are refused remotely |
| Local-only routes | Sidecar install and SFTP host-key approval (both were `admin`); a remote settings update keeps the local hook, antivirus and webhooks |
| Races and restarts | URL and request config change as one unit; the chosen folder survives a restart and wins over the row; deletion uses exactly the paths that were checked; revocation closes event sockets |
| Data loss (older bug, local too) | Deleting an unfinished download with its files no longer deletes an existing file of the same name |
| Media folders | Folder text is literal for `yt-dlp`: `%` is escaped, a folder containing `$name` is refused |
| Output | `--json` escapes `DEL`, C1 and bidi characters |

### 9.2 Binaries and memory

| Measurement | Value | Budget |
| :--- | ---: | :--- |
| Linux x64 `ezdl-daemon` default / `remote` / `remote,web-ui` (CI `51025124622`) | `21,196,792` / `21,857,912` / `21,999,096 B` | `<= 23,000,000` / — / `<= 24,000,000 B` |
| Linux x64 `ezdl` released / thin | `6,740,016` / `2,573,496 B` | `<= 8,000,000 B` |
| Windows x64 default daemon idle, no remote (empty DB, 4 warm runs, measured at `83db461`) | `~10.79 MB` working set, `~2.8 MB` private, `0` TCP listeners | `< 25 MB` |
| `BENCH-07` idle RSS, 10k rows, default daemon (Windows, measured at `83db461`) | `14.05` / `14.03 MB` (first, cold run `29.43 MB`) | `< 25 MB` |
| Remote-enabled daemon idle (`S6.2`, M6.1, not re-measured) | `13.15 MB` (`0` sessions), `14.00 MB` (`64`) | `< 30 MB` |

### 9.3 Desktop installers vs Phase 5

Phase 5 = run `50722696694` (`a91bca8`); M6.5 = run `50876915586` (`01450ee`); M6.7 = run `51025122257` (`afffd6c`). Bytes.

| Installer | Phase 5 | M6.5 | M6.7 | vs Phase 5 | vs M6.5 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| x86_64-pc-windows-msvc `setup.exe` | `9,077,964` | `7,836,135` | **`7,863,035`** | `-1,214,929` | `+26,900` |
| x86_64-pc-windows-msvc `.msi` | `12,738,560` | `11,046,912` | **`11,075,584`** | `-1,662,976` | `+28,672` |
| aarch64-pc-windows-msvc `setup.exe` | `7,995,476` | `6,949,527` | **`6,969,525`** | `-1,025,951` | `+19,998` |
| x86_64-apple-darwin `.dmg` | `12,341,778` | `11,377,403` | **`11,408,433`** | `-933,345` | `+31,030` |
| aarch64-apple-darwin `.dmg` | `11,371,017` | `10,310,820` | **`10,342,067`** | `-1,028,950` | `+31,247` |
| x86_64-linux `.deb` | `14,513,954` | `13,467,870` | **`13,502,072`** | `-1,011,882` | `+34,202` |
| x86_64-linux `.rpm` | `14,521,337` | `13,472,193` | **`13,506,179`** | `-1,015,158` | `+33,986` |
| x86_64-linux `.AppImage` (limit 120 MB) | `91,806,200` | `90,868,216` | **`90,888,696`** | `-917,504` | `+20,480` |
| aarch64-linux `.deb` | `13,882,426` | `12,860,320` | **`12,895,728`** | `-986,698` | `+35,408` |
| aarch64-linux `.rpm` | `13,888,493` | `12,867,205` | **`12,900,115`** | `-988,378` | `+32,910` |
| aarch64-linux `.AppImage` (limit 120 MB) | `89,356,808` | `88,439,304` | **`88,480,264`** | `-876,544` | `+40,960` |

- Every native installer is `< 20,000,000 B` (AppImages bundle GTK/WebKit and have their own `120,000,000 B` limit).
- The sizes are **not** "unchanged within `0.05 MB`" against Phase 5: all are about `1 MB` **smaller**. `[profile.dist]` gained `panic = "abort"` at M6.1 (`fe7c18f`), which shrinks the bundled sidecars. Since that change they are flat: the largest movement from M6.5 to M6.7 is `40,960 B`. No installer grew against Phase 5.

### 9.4 Local gates (Windows x64 dev host)

| Gate | Result |
| :--- | :--- |
| `cargo fmt`, `cargo clippy -D warnings` (default and `web-ui,plugins,remote,tui`) | **PASS** |
| All workspace tests, default features (test binaries run in parallel) | **PASS** — `413` passed, `0` failed, `3` ignored |
| Same with `dm-daemon/web-ui,dm-daemon/plugins,dm-cli/remote,dm-cli/tui` | **PASS** — `497` passed, `0` failed, `5` ignored |
| `m61_resume`, 10 consecutive runs | **PASS** — `12/12` each |
| `chaos_recovery` corruption test (fixed sleep replaced by a checkpoint wait), 10 runs under load | **PASS** — `10/10` |
| Desktop Rust (fmt, clippy, tests) | **PASS** — `49` + `4` + `9` tests |
| Desktop / Web UI / extension frontends | **PASS** — `73` / `35` / `116` Vitest tests |
| `apps/web` reproducible build (`scripts/hash-dist.mjs`) | `11dabe85c60681e6681c378711875af0757b3fd85dbd2595aeb63c0d3b6bd2ff` |
| Fuzz targets compile | **PASS** — `17` |
| `openspec validate --all --strict` | **`26 passed, 0 failed`** |
| `cargo audit`, `cargo deny`, Linux boundary baselines | CI only (tools not installed locally) |
| `Cargo.lock` since `a594891` | unchanged (`0` new crates) |

### 9.5 Deferred and known limits

- Release desktop bundles ship the default daemon (no remote, Web UI or plugins). The OCI image has `remote` + `web-ui`, no plugins.
- `yt-dlp` redirects are not policed: an `admin` key holder can steer media requests to internal addresses.
- A remote `control` key can pause, resume, restart or cancel any download, including local ones; only file access is limited to the root. An `admin` key can change the network settings, including proxy and DoH.
- Media downloads cannot be saved under a folder whose path contains `$name`; `yt-dlp` offers no escape for it.
- `post_hook` does not run for media jobs. The plugin host has no OS memory/CPU quota or `seccomp`; no `wasmtime` comparison.
- The release job builds the `arm64` image under QEMU, not on a native runner as `OQ-6.9` described. No image digest until a version tag is pushed. No image vulnerability scanner.
- Not measured: Argon2 on ARM hardware, verified-key cache-hit latency, Safari, Windows Terminal and `xterm`.
- Weaker tests than the spec wording: Argon2 saturation, `last_used_at` throttling, logout status and size-before-read. No database scan for remote API-key plaintext, no FTPS/FTP resume test, no end-to-end test of an accepted remote refresh (it needs a public address; its parts are tested), no test for remote torrent `allow_lan_peers`, for the UDP tracker address check or for the output of `ezdl remote key create`; the WebSocket flood test opens no local subscriber; CI does not assert the `h3` version.
