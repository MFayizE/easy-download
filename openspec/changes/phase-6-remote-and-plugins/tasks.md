# Tasks: Phase 6 — Remote Daemon, Web UI, TUI, OCI/systemd & WASM Plugins

> **Gate 2 Status:** Locked for Architect audit. **No application code exists yet.** Milestone 6.1 starts only after the Architect audits `audit_phase6_gate2.txt` and greenlights it. **Standing gate suite for EVERY milestone:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked -j 1`, desktop Rust (`fmt`/`clippy`/`test`) + frontend (`check`/`lint`/`vitest`/`build`/`size`/`security:tauri`), extension `npm test && npm run security`, 6-target zero-banned (`ring reqwest openssl openssl-sys native-tls ssh2 libssh2-sys axum-extra zstd-sys liblzma-sys`) + single `h3 v0.0.9` + thin-client leak gates **with and without** each new feature, zero-ignore `cargo audit --deny warnings` + `cargo deny check`, Desktop installers `< 20,000,000 B` and unchanged within `0.05 MB`, `openspec validate --all --strict`, all CI jobs green; then STOP for audit.

## 0. Gates

- [x] `0.1` Phase 5 archived (`3b5b24d`), Phase 6 Gate 1 approved (`OQ-6.1`–`OQ-6.16`, `P1`–`P8`).
- [x] `0.2` Gate 2: this change + doc amendments `02`/`03`/`06`/`07`/`09` (docs only).

## 1. Milestone 6.1 — Remote Core (`dm-ipc`/`dm-daemon` feature `remote`) + Phase 5 Folds

- [x] `1.1` Non-HTTP `resume` (Design §9): `dl_resume:{id}` non-secret descriptors, `resume`/`resume_all` dispatch by `downloads.scheme` through `start_protocol_job`, `.edpart`/piece-verified offsets, scrub on cancel/delete/complete, crash reconciliation `Running → Paused`; tests for Metalink/torrent/SFTP/FTPS/FTP incl. kill-switch pause→resume and a sentinel scan proving zero secrets in DB/WAL/SHM/resume dir.
- [x] `1.2` UDP tracker dual-stack fallback: iterate every SSRF-validated address in `announce_udp_tracker_with_resolver`; test with an unreachable first address.
- [x] `1.3` `remote` feature skeleton: `TlsListener` (`tokio-rustls 0.26.6`, `rustls 0.23.49` `aws_lc_rs`+`tls12`, ALPN `h2`/`http/1.1`, `10 s` handshake timeout, `Semaphore(256)`), daemon flags (Design §4), fail-closed startup refusals, key-file permission check (Unix mode / Windows DACL), `/v1/health` `insecure` field; default-off proof test (no TCP listen socket in a default daemon).
- [x] `1.4` `rcgen 0.14.12` with `default-features = false, features = ["aws_lc_rs", "pem"]` for `ezdl remote cert generate` (prints SHA-256 fingerprint; key `0600`); **add `--features remote` to the 6-target zero-`ring` gate and to `cargo audit`/`cargo deny`** (P2).
- [x] `1.5` API-key store: `remote_keys` migration, `ezdl_<id8>_<secret43>` generation (`getrandom`), Argon2id (`argon2 0.6.0`, `m=19 MiB,t=2,p=1` floor) PHC verifier only; local-only routes `GET|POST /v1/remote/keys`, `DELETE /v1/remote/keys/{id8}` + `ezdl remote key create|list|revoke` (secret printed once).
- [x] `1.6` P1 verification stack: `>256`-byte rejection before Argon2; per-IP failure bucket consulted first; `spawn_blocking` + `Semaphore(4)` with `2 s` acquire timeout → `503`; verified-key cache (`<=64`, `60 s`, SHA-256 key, linear constant-time scan, revoke eviction, shutdown clear); dummy Argon2 for unknown ids; uniform `401`.
- [x] `1.7` Sessions + CSRF + WS: `POST|GET|DELETE /v1/auth/session`, `__Host-ezdl_session` cookie, in-memory store (`<=64`, `30 min`/`12 h`, rotate on login), `X-EZDL-CSRF` + exact `Origin` (login included, P5), WS `Origin`+cookie, remote subscriber sub-caps `8` total / `4` per client inside `MAX_WS_SUBSCRIBERS=32`; cookie login disabled on plaintext.
- [x] `1.8` Scope-policy table (Design §6) compiled in, deny-by-default; route-enumeration completeness test; every-route × every-scope × {local-only, admin-disabled, admin-enabled} matrix test; `GET /v1/vault/*` `405` over HTTPS.
- [x] `1.9` P6 `--remote-dest-root` confinement on all listed routes (canonicalize, symlink/junction escape refused); forced `allow_private_network=false` below local callers; remote enqueue SSRF tests (`127.0.0.1`, `169.254.169.254`, RFC1918).
- [x] `1.10` P4 `--trust-proxy` / `--trusted-proxy-cidrs` parsing and right-to-left `X-Forwarded-For` walk; spoofed-header tests with/without flag; refusal of `--trust-proxy` on non-loopback without explicit CIDRs.
- [x] `1.11` Hostile suite: brute force (10k attempts → `429`), timing uniformity (unknown id vs wrong secret), `?token=` rejection, cookie attribute assertions, missing/foreign `Origin`, slow-handshake + 300-connection flood keeps `/v1/health` responsive, TLS 1.0/1.1 client refused (`U12`), plaintext non-loopback refusal, zero-keys refusal.
- [x] `1.12` Fuzz targets `fuzz_remote_auth_header` and `fuzz_cookie_header` (15 total compile in CI); CI jobs `remote-ci` + default-daemon size gate (`<= 23,000,000 B` Linux x64) + dependency-tree gate proving the default daemon gains no remote/web/plugin/TUI crates.
- [x] `1.13` Spikes: **S6.1** Argon2 calibration on ARM NAS-class (record ms/hash, memory, floor stays `19 MiB`); **S6.2** idle RSS with remote enabled and 0/64 sessions (`< 30 MB`); **S6.4** `Secure` cookie behaviour on loopback/localhost (Chromium, Firefox; Safari documented).
- **Exit 6.1:** `T29`–`T34`, `T36`, `T37`, `T41`, `T42` tests green; route-completeness green; default-feature binary unchanged; 0 new locked crates beyond `rcgen`/`tokio-rustls` direct pins already in the lockfile (verified by `Cargo.lock` diff); all standing gates green.

## 2. Milestone 6.2 — `ezdl --remote` & Hostile Auth Hardening

- [x] `2.1` `dm-cli` feature `remote` (on by default in the released CLI): `--remote <https-URL>`, `--token-env EZDL_REMOTE_TOKEN` (no `--token` argv), HTTPS-only (plaintext `--remote` refused before any socket), CLI never prints the key; the typed `dm-ipc` client (`IpcClient::connect_remote`, feature `remote-client`) serves HTTPS and WSS `/v1/events` over one shared `Arc<rustls::ClientConfig>`. Implemented directly on `tokio-rustls` (the client already hand-rolls the `hyper` HTTP/1.1 handshake over any stream, so `hyper-rustls`'s connector would only wrap the same step and is not added: `0` new crates).
- [x] `2.2` P7 `--pin-sha256`: custom `rustls::client::danger::ServerCertVerifier` (leaf SHA-256 `subtle` compare, validity-time check, `verify_tls12/13_signature` delegation to the `aws-lc-rs` provider); tests: matching pin works, wrong pin fails, **valid pin + wrong handshake signature fails**, expired self-signed fails; no skip-verify flag exists (CLI help scan test).
- [x] `2.3` Boundary: `dm-cli` tree may add only the whitelisted TLS crates (`hyper-rustls`, `tokio-rustls`, `rustls*`, `aws-lc-*`, `subtle`, `zeroize`, …); thin-client leak gate (no `rusqlite`/`axum`/`quinn`/`dm-core`/`dm-db`/`dm-net`/`dm-storage`); `ezdl` `<= 7,000,000 B` with `tui+remote`.
- [x] `2.4` Docs `06`/`07` conformance pass; **S6.5** platform-verifier vs pinned self-signed UX on Windows/macOS/Linux.
- **Exit 6.2:** plaintext `--remote` refused; pinned self-signed works end-to-end against the `M6.1` listener; CLI boundary + size gates green.

## 3. Milestone 6.3 — `apps/web` (same-origin, embedded) + Peers View

- [x] `3.1` Scaffold `apps/web` (Design §7 exact pins, own lockfile, `npm ci --ignore-scripts`, no `@tauri-apps/*`), token parity (`check-token-parity.mjs`), `check-web-security.mjs` (`W-1`…`W-8`) with negative fixtures for every rule.
- [x] `3.2` Daemon feature `web-ui`: embed built assets (`include_bytes!` generated module, no new crate), serve with CSP/security headers (`img-src 'self'`), CSP header test, assets `<= 400 KB`, JS gzip `<= 120 KB`, CSS gzip `<= 20 KB`.
- [x] `3.3` UI: login (key posted once → cookie; CSRF in memory only), virtualized download list, add URL, pause/resume/cancel, live `/v1/events`, settings (admin-gated), logout; no `localStorage`/`sessionStorage`/`document.cookie`.
- [x] `3.4` `GET /v1/downloads/{id}/peers` (engine snapshot via `watch`; remote callers get counts + per-webseed host only, peer IPs local-only) + Web/Desktop peers panel.
- [x] `3.5` CI `web-ci` (check/lint/test/build/size/audit/`security`/`tokens:parity`), `web-e2e` (Playwright Chromium: login, list, pause, missing CSRF ⇒ `403`, cross-origin WS refused, login CSRF ⇒ `403`), reproducible `apps/web` build (double-build SHA-256); `docs/design/phase-6-web-supply-chain-audit.md` via `supply-chain-risk-auditor` on the real lockfile.
- [x] `3.6` **S6.6** Playwright Chromium + Firefox cookie/CSP behaviour.
- **Exit 6.3:** `T32`, `T35` green; Playwright suite green; Desktop installers unchanged.

## 4. Milestone 6.4 — `ezdl tui`

- [x] `4.1` `dm-cli` feature `tui` (`ratatui 0.30.2`, `crossterm 0.29.0`; `default = ["remote", "tui"]`, `--no-default-features` stays the thin CLI): `ezdl tui` over local IPC or `--remote` through the same `IpcClient` (list/detail/peers/progress, pause/resume/cancel, add URL, search, delete confirm, help, live `/v1/events` with `250 ms..5 s` reconnect backoff and resync, render cadence `<= 10 Hz`); refuses non-TTY with exit `2` before touching the daemon; RAII `TerminalGuard` + panic hook restore the terminal; never executes server-supplied data. Thin `ezdl peers <ID>` (table / `--json`) for Web/Desktop parity.
- [x] `4.2` Terminal-injection sanitizer (`T40`, `crates/dm-cli/src/tui/sanitize.rs`): drops CSI / OSC (incl. `OSC 52`, `OSC 8`) / DCS / SOS / PM / APC sequences whole (payload included), all C0/C1 controls and bidi controls; every server-supplied string reaches a `Span`/`Line`/`Cell` only through it; unit + `proptest` invariants and a `TestBackend` proof that inspects every cell at `120x36` and `80x24`.
- [x] `4.3` Pure `TuiApp` state + `render(frame, &app)` on `TestBackend`; keybinding/modal tests; real-pty test (`script`, Linux CI) proving alternate-screen enter/leave and `q`; **S6.7** `ezdl` `remote+tui` vs thin sizes, TUI idle RSS and the sanitization proof; `ezdl` `<= 8,000,000 B`.
- [x] `4.4` Verification gate: CI `remote-ci` `ezdl` `<= 8,000,000 B` with the thin build free of `ratatui`/`crossterm`, `boundary-audit` proves no TUI crate outside `dm-cli` on all six Tier-1 targets (and in the desktop / native-host trees), locked `dm-cli` crate baseline.
- **Exit 6.4:** `T40` green; TUI boundary gate green.

## 5. Milestone 6.5 — OCI Images & systemd Templates

- [x] `5.1` `docker/Dockerfile` (3 stages: digest-pinned `node:22-bookworm-slim` builds `apps/web`; digest-pinned `rust:1.100-bookworm` builds `ezdl-daemon --features remote,web-ui` and the thin `ezdl`, then refuses any shared library the runtime lacks and any symbol newer than its glibc 2.41; runtime `gcr.io/distroless/cc-debian13:nonroot@sha256:...`), `USER 65532:65532`, `ENV EZDL_PORTABLE=/data`, `VOLUME /data /downloads`, `STOPSIGNAL SIGTERM`, exec-form `ENTRYPOINT`/`CMD`, exec-form `HEALTHCHECK ezdl --portable /data --no-autostart daemon status` (local socket: no TCP port, no `curl`, no shell); `.dockerignore`; hardened `docker/docker-compose.yml` (`read_only`, `cap_drop: [ALL]`, `no-new-privileges`, tmpfs `/tmp`, `pids_limit`, `mem_limit`, `stop_grace_period: 15s`, key/cert as mounted files).
- [x] `5.2` `packaging/systemd/` system unit (`ezdl` user, owner-only state/runtime/configuration directories, full sandbox, empty capability set with a `CAP_NET_RAW` drop-in note), `systemd --user` unit and a non-secret `daemon.env.example`.
- [x] `5.3` CI `container-ci` (`ubuntu-latest`, `contents: read`, no secrets, nothing pushed): Dockerfile/compose policy lint (every `FROM` `@sha256:`), real `linux/amd64` build, image `<= 60,000,000 B`, `Config.User == 65532:65532`, no shell, no secret in `inspect`/`history`; live container under `--read-only --cap-drop=ALL --security-opt=no-new-privileges --tmpfs /tmp:noexec` serving HTTPS + the Web UI with the locked CSP and an authenticated `/v1/health`, Docker `HEALTHCHECK` healthy, idle memory `< 30 MiB`, `SIGTERM` exit `0` in `< 2 s`; `systemd-analyze verify` + mandatory-directive check of both units. (The native `arm64` smoke of the original task text is covered by the release-time multi-arch build; see `S6.9` follow-up.)
- [x] `5.4` `release.yml` `publish-oci` (tag pushes only, never on `dry_run`): `linux/amd64,linux/arm64` build via SHA-pinned QEMU/Buildx/login/metadata actions, GHCR `ghcr.io/mfayize/easy-download` with version + commit tags (no `latest`), BuildKit provenance + SBOM, `actions/attest` of the pushed digest; `packages`/`id-token`/`attestations: write` granted to that job only.
- [x] `5.5` `docs/deployment/docker-and-systemd.md` (Compose quick start, key/cert bootstrap, backup, reverse proxy with `--trust-proxy`/`--public-origin`, systemd install, `CAP_NET_RAW`) and spike **S6.8** (container measurements) in `docs/benchmarks/phase-6-remote-baseline.md`.
- **Exit 6.5:** `T38` green on both arches; live `release.yml` dry-run publishes digest + provenance.

## 6. Milestone 6.6 — WASM Plugin SDK (`crates/dm-plugins`, `ezdl-plugin-host`)

- [ ] `6.0` **Spike gate:** **S6.10** benchmark `wasmi 2.0.6` vs `wasmtime 48.x` on a representative extractor/post-processor workload (decide runtime; `wasmtime 48.x` only if `wasmi` is too slow); **S6.11** plugin-host OS limits (Windows Job Object / Linux `rlimit`+`no_new_privs`+seccomp / macOS) and `wasmtime` build memory on CI runners. If the gate fails, re-scope per `OQ-6.1` before coding.
- [ ] `6.1` 13th crate `crates/dm-plugins` (`unsafe_code = "deny"`, `unwrap_used = "deny"`, `clippy::print_stdout = "deny"` in the host bin); `Cargo.toml` workspace + boundary lists updated; CI proves `dm-plugins`/`wasmi` absent from `dm-core`, `dm-cli`, `dm-native-host`, `ezdl-desktop`, default `dm-daemon`.
- [ ] `6.2` `wasmi::Config`: `enforced_limits(EnforcedLimits::strict())`, `allow_start_fn(false)`, `consume_fuel(true)` + `fuel_cost`, `Module::new` only, `StoreLimitsBuilder` (memory/tables/instances/memories, `trap_on_grow_failure`), `.wasm` cap `<= 8 MiB` on file length (P3).
- [ ] `6.3` Framed stdio protocol v1 (Design §8): `u32`-LE framing, caps before allocation, `reject_duplicate_keys`, closed error codes, host-call mediation (`fetch` via `dm-net`, `read_file` inside canonical `read_only_paths`), cleared environment, zero `daemon.token`/vault/API key to the host (test inspects the child environment and handles).
- [ ] `6.4` Plugin package + signature: `plugin.toml`, Ed25519 (`aws-lc-rs`) detached signature, SHA-256 approval (`ezdl plugin install|list|remove --approve-sha256`), version monotonicity; `PluginHost`/`PluginCapabilities` wiring (`register_capabilities`), daemon integration behind feature `plugins` (default off); remote install requires `admin`.
- [ ] `6.5` Reference plugins (URL resolver + post-processor) and docs.
- [ ] `6.6` Hostile-plugin suite: fuel exhaustion, memory bomb, deep recursion / stack overflow, giant data segment, undeclared host import, `start` function, host-call flood, output flood, time bomb (watchdog kills process), path traversal via `read_only_paths`, SSRF via `fetch`, malformed/duplicate sections, signature tamper, rollback; fuzz targets `fuzz_plugin_manifest`, `fuzz_plugin_frame` (17 total compile).
- [ ] `6.7` Budgets: `ezdl-plugin-host` `<= 4,000,000 B`; Desktop installers unchanged; CI `plugin-ci`.
- **Exit 6.6:** `T39`, `T43` green; containment tests green; default `ezdl-daemon` binary unchanged.

## 7. Milestone 6.7 — Phase 6 Exit

- [ ] `7.1` Live 6-target `release.yml` (`dry_run=true`) incl. image job: all installers `< 20,000,000 B`, default daemon `<= 23,000,000 B`, SLSA provenance, image digest.
- [ ] `7.2` `docs/benchmarks/phase-6-remote-baseline.md` (sizes, idle RSS with/without remote, Argon2/cache latencies, image sizes, container `SIGTERM` timing), README/`07`/`09` sync, ledger update.
- [ ] `7.3` `openspec-verify-change`, `openspec validate --all --strict`, `audit_phase6_exit.txt`, wait for Architect Phase 6 exit sign-off, then archive.

## 8. CI Job Inventory (target ≈ 27 jobs)

Existing 21 + `remote-ci`, `web-ci`, `web-e2e`, `docker-smoke (amd64)`, `docker-smoke (arm64)`, `plugin-ci`. Fuzz-compile grows `13 → 17` targets (`fuzz_remote_auth_header`, `fuzz_cookie_header`, `fuzz_plugin_manifest`, `fuzz_plugin_frame`).
