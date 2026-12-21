# Proposal: Phase 6 — Authenticated Remote Daemon, Web UI, TUI, OCI/systemd Packaging & Sandboxed WASM Plugins

> **Gate 2 Status:** Draft for Architect Review — **NO Phase 6 code, NO `Cargo.toml` / `ci.yml` / `release.yml` edits, NO new crate / app / Dockerfile until the Architect audits `audit_phase6_gate2.txt` and greenlights Milestone 6.1.** Gate 1 (`audit_phase6_gate1.txt`) is APPROVED with locked decisions `OQ-6.1`–`OQ-6.16` and patches `P1`–`P8` (all folded into `design.md`).

## Why

Phases 1–5 ship a complete local download manager (daemon + CLI + Tauri desktop + browser extension + media + multi-protocol), but the daemon is reachable **only** through an OS-ACL'd local socket / Named Pipe. Phase 6 (`docs/architecture/09`) delivers the roadmap's Tier-2 target — Linux / Docker / NAS headless operation — without weakening the local-only default:

1. **Authenticated remote daemon mode** (`--listen-remote`, TLS-only, Argon2id-hashed scoped API keys, rate limiting) serving the *same* handlers behind a deny-by-default per-route scope table.
2. **Remote Web UI (`apps/web`)** served same-origin from the daemon, plus **`ezdl --remote`** and **`ezdl tui`**.
3. **Official multi-arch OCI images** (`linux/amd64`, `linux/arm64`) and hardened `systemd` templates.
4. **Sandboxed WASM Plugin SDK** (`wasmi`, out-of-process `ezdl-plugin-host`, deny-by-default capabilities).
5. **Phase 5 follow-ups** folded in: non-HTTP `resume`, UDP tracker dual-stack fallback, read-only peers view.

Gate 1 empirical facts that shaped this proposal (`[EMP]`, scratch builds outside the repo): the remote stack adds `+491,520 B` to the daemon and **0** new locked crates; `wasmi 2.0.6` hello-world is `2.15 MB` vs `wasmtime` `10.7–12.7 MB`; the CI-built `aarch64` daemon needs `GLIBC_2.39` (distroless `cc-debian12` fails, `cc-debian13` runs); a `--read-only --cap-drop ALL --user 65532` container starts, idles at `2.85 MiB` (cgroup) and exits `0` in `475 ms` on `SIGTERM`.

## What Changes

- **New 13th acyclic workspace crate `crates/dm-plugins`** (`unsafe_code = "deny"`, `unwrap_used = "deny"`, `MIT OR Apache-2.0`): `PluginHost` implementation, manifest/signature verification, framed-stdio protocol v1 and the `ezdl-plugin-host` binary (`wasmi 2.0.6`). It is **never** a dependency of `dm-core`, `dm-cli`, `dm-native-host`, `ezdl-desktop` or the default-feature `ezdl-daemon`.
- **`dm-ipc` / `dm-daemon` cargo feature `remote`** (default off): TLS listener (`tokio-rustls 0.26.6`, `aws-lc-rs`), remote auth middleware, API-key store, sessions, CSRF, rate limiter, scope table, `--remote-dest-root` jail, `--trust-proxy` / `--trusted-proxy-cidrs`; feature `web-ui` (default off) embeds `apps/web`.
- **`apps/web`** (own npm workspace-free project, Svelte 5 + Vite 8 exact pins, strict CSP, `check-web-security.mjs`, token parity).
- **`dm-cli`**: features `remote` (`--remote`, `--token-env`, `--pin-sha256`) and `tui` (`ratatui 0.30.2`, `crossterm 0.29.0`), plus `ezdl remote key|cert` and `ezdl plugin` subcommands.
- **Packaging:** `Dockerfile` pinned to `gcr.io/distroless/cc-debian13:nonroot@sha256:<digest>`, `packaging/systemd/` templates, compose docs, GHCR publish with `actions/attest` provenance + SBOM.
- **Additive `/v1` routes:** `POST|DELETE /v1/auth/session`, `GET|POST|DELETE /v1/remote/keys` (local IPC only), `GET /v1/downloads/{id}/peers`; non-HTTP `resume` support in `POST /v1/downloads/{id}/resume`.
- **Phase 5 folds:** non-secret resume descriptors + `start_protocol_job` resume for Metalink/torrent/SFTP/FTPS/FTP; UDP tracker validated-address fallback.
- **Security & fuzzing:** threats `T29`–`T43`; new fuzz targets `fuzz_remote_auth_header`, `fuzz_cookie_header`, `fuzz_plugin_manifest`, `fuzz_plugin_frame`.

## Capabilities

### New Capabilities (Draft)
- `remote-daemon-and-auth`: opt-in TLS-only remote listener, API keys, scopes, sessions/CSRF, rate limiting, trusted-proxy handling, destination jail.
- `remote-web-ui`: same-origin embedded `apps/web` with strict CSP, cookie sessions and security gates.
- `cli-remote-and-tui`: `ezdl --remote`, certificate pinning, `ezdl tui`, `ezdl remote`.
- `container-and-systemd-packaging`: digest-pinned distroless OCI images and hardened `systemd` templates.
- `wasm-plugin-sdk`: out-of-process `wasmi` plugin host with enforced limits, signed plugins and capability grants.

### Modified Capabilities (Draft)
- `daemon-ipc-and-cli`: non-HTTP `resume`, `/v1/downloads/{id}/peers`, `/v1/auth/session`, `/v1/remote/keys`.
- `bittorrent-and-webseed`: UDP tracker dual-stack fallback.
- `workspace-and-ci`: 13th crate `dm-plugins`, new boundary / size / image / web / plugin gates.

## Impact

- **Invariants preserved (CI-enforced):** zero `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `ssh2`, `libssh2-sys`, `axum-extra`, `zstd-sys`, `liblzma-sys` on all 6 Tier-1 targets (including with `--features remote`); single `h3 v0.0.9`; zero-ignore `cargo audit --deny warnings` + `cargo deny check`; Desktop installers `< 20,000,000 B` and unchanged within `0.05 MB`; default-feature `ezdl-daemon` `<= 23,000,000 B` and idle RSS `< 25 MB`; `ezdl-desktop`, `dm-core`, `dm-cli` (thin-client allow-list), `dm-native-host` purity boundaries untouched.
- **Default-local-only:** a default daemon opens **no** TCP socket; the remote listener exists only when `--listen-remote` is given, never accepts the local file token, and refuses to start without TLS (or an explicit loopback `--trust-proxy`), without a configured key, or with an unsafe key file.
- **Non-goals:** ACME, OIDC/SSO, multi-user tenancy, plugin marketplace, JIT WASM in the default build, `librqbit-dht`/`librqbit-utp`, magnet BEP-9 metadata fetch, Windows/macOS container images.
