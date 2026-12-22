# Design: Phase 6 — Remote Daemon, Web UI, TUI, OCI/systemd & WASM Plugins

> **Status:** Implemented in `M6.1`–`M6.6`, verified at `M6.7`; pending the Architect's Phase 6 exit sign-off. `OQ-6.1`–`OQ-6.16` and patches `P1`–`P8` were locked at Gate 1 approval; notes marked *As shipped* record where the code differs from the text locked at Gate 2. Fact tags: `[DOC]` canonical docs · `[SRC]` upstream source/docs · `[3P]` registry/API · `[REPO]` this repo · `[EMP]` measured in Gate 1 scratch builds · `[UNV]` unverified → named spike `S6.x`.

## 1. Architecture Overview

```
apps/web (Svelte 5, embedded via feature `web-ui`) ─┐
ezdl --remote / ezdl tui (dm-cli features) ─────────┤ HTTPS + WSS, API key / cookie session
                                                    ▼
                    dm-ipc  feature `remote`:  TlsListener ─► RemoteAuth ─► ScopePolicy ─► build_router (SAME handlers)
Local IPC (UDS / Named Pipe, OS ACL, file token) ──────────────────────────► build_router  (unchanged, no Origin allowed)
                                                    ▼
                                 dm-daemon DownloadManager (+ start_protocol_job resume)
                                                    │ framed stdio, no secrets
                                                    ▼
                         ezdl-plugin-host (dm-plugins, wasmi)  ── separate process, never in desktop / default daemon
```

- `crates/dm-plugins` is the **13th acyclic crate**. Without features it depends only on `wasmi 2.0.6`, `serde`, `serde_json`, `sha2` and `base64` (the sandbox binary). The `supervisor` feature (daemon side) adds `dm-net`, `dm-platform`, `aws-lc-rs` (Ed25519), `tokio`, `tokio-util` and `url`. `dm-daemon` enables it only behind its `plugins` feature (default off).
- The remote listener is a **second transport** for the same `axum::Router` handlers. It uses a **separate middleware stack**; the local stack (`auth_and_origin_middleware`: file token + reject any `Origin`) is not modified `[REPO crates/dm-ipc/src/server.rs:517]`.

## 2. Locked Decisions (Gate 1 approval)

| ID | Locked decision |
| :-- | :-- |
| **OQ-6.1** | One Phase 6, `M6.1`–`M6.7`; WASM plugins last (`M6.6`) behind spike `S6.10`; plugin host strictly out-of-process, never in `ezdl-desktop` or default `ezdl-daemon`. |
| **OQ-6.2** | User PEM (`--tls-cert`/`--tls-key`; group/world-readable key ⇒ refuse start) + `ezdl remote cert generate` via `rcgen 0.14.12` **`default-features = false, features = ["aws_lc_rs", "pem"]`** (default features include `ring` `[SRC rcgen-0.14.12/Cargo.toml]`). No ACME. |
| **OQ-6.3** | Non-loopback bind without TLS refused; loopback plaintext only with `--trust-proxy`; non-loopback plaintext only with `--insecure-allow-plaintext-remote` + loud warning + `/v1/health` `insecure:true` + **browser cookie sessions disabled** (Bearer API key only). |
| **OQ-6.4** | `ezdl_<id8>_<secret43>` keys, 256-bit random, shown once, Argon2id PHC verifier in SQLite, never the local file token, scoped, revocable. |
| **OQ-6.5** | Deny-by-default static per-route scope table (`read`/`control`/`admin`; new keys `read`); `admin` routes disabled remotely unless `--remote-admin`. |
| **OQ-6.6** | Same-origin embedded `apps/web` behind default-off feature `web-ui`; no CORS headers; the one accepted browser origin is `--public-origin`, exact-match (never `*`/`null`). |
| **OQ-6.7** | `__Host-ezdl_session` (`HttpOnly; Secure; SameSite=Strict; Path=/`, no `Domain`), 256-bit id, in-memory (`<= 64`, 30 min idle / 12 h absolute, rotated on login), `X-EZDL-CSRF` + exact `Origin` on state-changing requests **and login**, WS `Origin` + cookie; zero tokens in URL / `localStorage` / `sessionStorage`. Safari does not exempt `http://localhost` from `Secure` cookies `[DOC MDN]` ⇒ `--trust-proxy` expects HTTPS at the proxy; plaintext remote disables cookie login. |
| **OQ-6.8** | `gcr.io/distroless/cc-debian13:nonroot@sha256:<pinned-digest>` for amd64 + arm64, `USER 65532:65532`, read-only rootfs, `VOLUME /data`, exec `HEALTHCHECK ["/usr/local/bin/ezdl","--portable","/data","status"]` (as shipped: `--no-autostart daemon status`, so a check never starts a second daemon). |
| **OQ-6.9** | GHCR multi-arch on native runners, `actions/attest` SLSA provenance + SBOM, version + digest tags, no `latest` until v1.0. *As shipped:* `release.yml` `publish-oci` builds `arm64` under QEMU on an `amd64` runner and tags version + commit SHA; native `amd64` and `arm64` images are built and smoke-tested by `ci.yml` `container-ci`. |
| **OQ-6.10** | `ezdl --remote`: feature `remote` on in the released CLI, `--token-env EZDL_REMOTE_TOKEN` only (never `--token` argv), HTTPS-only, `rustls-platform-verifier` + optional `--pin-sha256`, **no insecure-skip-verify flag**. |
| **OQ-6.11** | `ezdl tui`: feature `tui` on in the released CLI (`ratatui 0.30.2` + `crossterm 0.29.0`), local IPC or `--remote`, refuses non-TTY. |
| **OQ-6.12** | `wasmi 2.0.6` default in `crates/dm-plugins` (`ezdl-plugin-host`); `wasmtime 48.x` LTS fallback only if `S6.10` proves `wasmi` too slow (48.0.0 LTS EOL **2028-08-20**, MSRV `1.95.0` — `U14` upgraded to `[DOC]` per Architect); zero WASI in v1; Ed25519 (`aws-lc-rs`) signatures + user-approved SHA-256 + `PluginCapabilities`. |
| **OQ-6.13** | Fold: (a) non-HTTP `resume` (`M6.1`), (b) UDP tracker dual-stack (`M6.1`), (c) read-only `GET /v1/downloads/{id}/peers` + Web/Desktop peers view (`M6.3`). Keep `librqbit-dht`, `librqbit-utp`, magnet BEP-9 deferred. |
| **OQ-6.14** | `packaging/systemd/` hardened templates validated by `systemd-analyze security`; `CAP_NET_RAW` documented, off by default. |
| **OQ-6.15** | Per-IP failure bucket (10/min burst → lockout 1 min…15 min) + global 4-permit Argon2 `Semaphore` + verified-key cache (**P1**). |
| **OQ-6.16** | `--remote-dest-root` confinement on every path-bearing route (**P6**). |

## 3. Locked Patches P1–P8 (normative)

### 3.1 P1 — Argon2id cost control, oversized-token rejection, verified-key cache (`ADR-028` / `T30`)
1. **Size gate first:** any `Authorization` header value or login `key` field `> 256` bytes is rejected (`400`/`401`, uniform body) **before** hashing, parsing or touching Argon2.
2. **Failure bucket before cost:** the per-IP failure bucket is consulted *before* a permit is requested; a locked-out IP gets `429` + `Retry-After` and never reaches Argon2.
3. **Bounded Argon2:** verification runs in `tokio::task::spawn_blocking` guarded by a global `Semaphore(4)`; permit acquisition has a bounded timeout (`2 s`) → `503` + `Retry-After: 1` (the failure is *not* charged to the caller's bucket). Parameters `m = 19 MiB, t = 2, p = 1` (floor; calibrated upward on target hardware by `S6.1`, never below the floor) `[UNV→S6.1]`.
4. **Verified-key cache:** in-memory only, `<= 64` entries, `60 s` TTL, entry = `(SHA-256(full_raw_key), id8, scope, inserted_at)`. Lookup is a **linear scan of all entries with `subtle::ConstantTimeEq` and no early exit** (no hash-map timing on attacker input). Hit ⇒ skip Argon2 (microseconds, ARM-NAS polling for `ezdl tui` / API clients). Eviction: TTL, oldest entry at capacity, **immediate eviction on revoke** (`DELETE /v1/remote/keys/{id8}` clears matching `id8`), cleared on shutdown; never persisted. SQLite stores **only** Argon2id PHC verifiers.
5. **Miss path:** unknown `id8` ⇒ run a dummy Argon2 against a fixed PHC whose `(m, t, p)` are **exactly the parameters used for real keys** (built from the same constants, asserted equal by a unit test) so existence is not a timing oracle; wrong secret ⇒ same cost, same `401` body/status.

### 3.2 P2 — `rcgen` zero-`ring` pin (`ADR-027`)
`rcgen = { version = "0.14.12", default-features = false, features = ["aws_lc_rs", "pem"] }` (`ring` is in `default` `[SRC]`); `--features remote` is added to the 6-target zero-`ring`/banned-crate CI gate **and** to the `cargo audit`/`cargo deny` jobs.

### 3.3 P3 — `wasmi 2.0.6` compile-time & IPC hardening (`ADR-032` / `T39`)
`wasmi::Config` MUST set: `enforced_limits(EnforcedLimits::strict())` (default is **no** limits `[SRC wasmi-2.0.6 config.rs:470]`; `strict()` = 1000 globals, 10,000 functions, 100 tables, 1000 element/data segments, 1 memory, 32 params/results, `>= 40` avg bytes/function), `allow_start_fn(false)` `[SRC :389]`, `consume_fuel(true)` with `wasmi`'s default fuel costs (*As shipped:* no `CustomFuelCosts`); per-`Store` `StoreLimitsBuilder` `memory_size`, `table_elements`, `instances(1)`, `tables`, `memories(1)`, `trap_on_grow_failure(true)` `[SRC limiter.rs]`; hard `.wasm` input cap `<= 8 MiB` checked on file length **before** read. `Module::new` (validating) only — never `new_unchecked`. Host IPC is `dm-native-host`-grade (§8). `ezdl-plugin-host` receives **no** `daemon.token`, no vault secret, no API key, a cleared environment. CI proves `dm-plugins`/`wasmi` are absent from `cargo tree` of `dm-core`, `dm-cli`, `dm-native-host`, `ezdl-desktop` and default-feature `dm-daemon`.

### 3.4 P4 — `--trust-proxy` / `--trusted-proxy-cidrs` (`ADR-028` / `T37`)
- `--trusted-proxy-cidrs <CIDR,…>` (hand-parsed `std::net::IpAddr` + prefix, no new crate). Default when `--trust-proxy` is set: `127.0.0.1/32, ::1/128`. `--trust-proxy` with a non-loopback `--listen-remote` **and no explicit CIDRs** ⇒ refuse to start.
- Client-IP resolution: (1) if `peer_addr` ∉ trusted CIDRs ⇒ client = `peer_addr`, all `X-Forwarded-*` ignored; (2) else take `X-Forwarded-For` entries **right-to-left**, stripping entries inside trusted CIDRs, the first untrusted entry = client; an unparsable entry ends the walk and the previous hop is used (never the left-most attacker-controlled value); no header ⇒ `peer_addr`.
- `X-Forwarded-Proto` is honoured only from a trusted peer; cookie login additionally requires `--public-origin https://…` (the exact origin used for `Origin` checks).

### 3.5 P5 — Login CSRF, WS sub-cap, `apps/web` gate (`ADR-028` / `ADR-029` / `T32` / `T35` / `T42`)
- `POST /v1/auth/session` requires an exact `Origin` match with `--public-origin` (login CSRF) and `Content-Type: application/json`; a missing/foreign `Origin` ⇒ `403`.
- `MAX_WS_SUBSCRIBERS = 32` `[REPO]` stays the global cap; remote subscribers are capped at `8` total and `4` per client-IP/session **inside** it, so local Desktop/Extension always keep `>= 24` slots.
- `apps/web` CSP tightened: `img-src 'self'` (no `data:`; icons are inline SVG), enforced by `apps/web/scripts/check-web-security.mjs` (pure `checkAll()` + negative fixtures, desktop/extension pattern) and `check-token-parity.mjs`.
- When `--insecure-allow-plaintext-remote` is active the cookie-login endpoint returns `403 cookie_login_disabled`; Bearer API key only.

### 3.6 P6 — Uniform `--remote-dest-root` confinement (`OQ-6.16` / `T33`)
For **every remote caller (any scope)**, these routes canonicalize each supplied path (`dest_dir`, `default_dest_dir`, rule `dest_dir`/templates' static prefix) with the existing `SafeDestPath` logic, require `starts_with(canonical(--remote-dest-root))`, and refuse symlink/junction escapes (`400 InvalidUrl`-class `DEST_OUTSIDE_ROOT`): `POST /v1/downloads`, `POST /v1/protocols/metalink`, `POST /v1/protocols/torrent`, `POST /v1/media/enqueue`, `PUT /v1/settings`, `POST /v1/rules`, `PUT /v1/rules/{id}`. Default root `<data>/downloads`; an omitted `dest_dir` resolves *inside* the root. Local IPC callers are unaffected.

Hardening added at M6.7: remote callers may not name a proxy, may not add `ftp://`/`ftps://` downloads (the vault FTP password would go to the named host), get `allow_lan_peers = false` on torrents, and must give media file names as plain names. A key revoked while it is being verified is rejected, and revocation closes its event sockets.

Also at M6.7: the vault-credential schemes refused remotely are `ftp`, `ftps`, `sftp`, `s3`, `hf` and `gh`; a remote refresh sends only the caller's headers and referrer, uses no proxy or private-network opt-in, and needs the job's folder inside the root, as do extract, `cancel` with `delete_partial`, `resume` with `restart_from_zero` and `delete_file`; only `http(s)` downloads can be refreshed; the folder chosen at enqueue is persisted, before the download row, so neither a restart nor a dropped connection can move a download. A download's URL and its request config are written and read as one unit under a lock, and a refresh finishes its writes even if the caller disconnects. The pinned folder wins over the row, so a run that finds another folder there restarts from zero in the pinned one. A stored relative path is resolved against the daemon's working directory, as the writer does, before the jail check, and deletion checks the paths again after the running job has stopped. In a media folder `%` is escaped for `yt-dlp`; `$name` has no escape there, so such a folder is refused for every caller. A remote request may name neither.

### 3.7 P7 — `--pin-sha256` full verifier (`ADR-030`)
`ezdl --remote … --pin-sha256 <hex>` installs a custom `rustls::client::danger::ServerCertVerifier` `[SRC rustls-0.23.49 src/verify.rs:69]` that (1) computes SHA-256 of the **leaf certificate DER** and compares with `subtle`, (2) checks `not_before <= now <= not_after`, (3) **delegates** `verify_tls12_signature` / `verify_tls13_signature` to `rustls::crypto::verify_tls12_signature` / `verify_tls13_signature` with the `aws-lc-rs` provider's `signature_verification_algorithms` `[SRC src/webpki/verify.rs:155,192]` (so the handshake signature is genuinely verified — a pin alone would let any holder of the public certificate impersonate the server), and (4) supports only the provider's schemes. Without `--pin-sha256` the platform verifier is used. No flag disables verification.

### 3.8 P8 — Digest-pinned image, CA bundle spike, non-HTTP `resume` (`ADR-031` / `M6.1`)
`Dockerfile` uses `FROM gcr.io/distroless/cc-debian13:nonroot@sha256:<digest>` (CI fails if the base lacks `@sha256:`); `S6.3` verifies `/etc/ssl/certs/ca-certificates.crt` exists in that image (needed by `rustls-platform-verifier` on Linux for outbound HTTPS downloads) and re-pins the digest each release via a PR bot-free manual step. Non-HTTP `resume` design: §9.

## 4. Remote Daemon: Listener, Fail-Closed Startup, Flags

Flags (daemon): `--listen-remote <ADDR>`, `--tls-cert <PEM>`, `--tls-key <PEM>`, `--public-origin <URL>`, `--trust-proxy`, `--trusted-proxy-cidrs <CIDR,…>`, `--insecure-allow-plaintext-remote`, `--remote-admin`, `--remote-dest-root <DIR>`. There are no environment equivalents. `--public-origin` (Architect ruling d) is normalized and **must be strict `https://host[:port]`** — no path, query, fragment, userinfo or trailing slash — whenever cookie login is enabled; anything else refuses to start.

Startup refusals (exit non-zero, message names the flag): non-loopback bind w/o TLS and w/o `--insecure-allow-plaintext-remote`; loopback plaintext w/o `--trust-proxy`; key file readable by group/other (Unix mode check; Windows owner-only DACL check); unreadable/invalid PEM; **zero non-revoked API keys**; `--trust-proxy` + non-loopback bind w/o explicit CIDRs; `--public-origin` missing when cookie login is possible (HTTPS listener or trusted proxy) — in which case cookie login is simply disabled with a warning rather than refusing (Bearer remains).

TLS: `tokio_rustls::TlsAcceptor` over `rustls 0.23.49` (`aws_lc_rs`, `tls12`, no `ring`), ALPN `h2`,`http/1.1`, `10 s` handshake timeout, connection `Semaphore(256)`, existing `2 MiB` body limit, HTTP/2 stream limits `[EMP: scratch listener served h2 to curl; plain HTTP to the TLS port got no response]`.

Default-off proof: a default `ezdl-daemon` opens **no** TCP listen socket (integration test enumerates sockets of the child process).

## 5. Authentication, Sessions, CSRF, Rate Limiting (`ADR-028`)

- **Key format** `ezdl_<id8>_<secret43>` (`id8` = 8 chars base32/hex id, `secret43` = 43-char base64url of 32 random bytes from `getrandom`). SQLite table `remote_keys(id8 PK, label, scope, phc, created_at, last_used_at, revoked_at)`; only the Argon2id PHC verifier is stored. Keys are created/listed/revoked **only** through local IPC routes `/v1/remote/keys*` (`ezdl remote key create|list|revoke`); the secret is printed once.
- **Bearer path** (CLI/TUI/API): `Authorization: Bearer ezdl_…` only; `?token=`/`?key=` in any URL ⇒ `400` and never logged.
- **Cookie path** (Web UI, HTTPS or trusted-HTTPS-proxy only): `POST /v1/auth/session {"key":"…"}` → verify (P1) → new 256-bit session id → `Set-Cookie: __Host-ezdl_session=<id>; HttpOnly; Secure; SameSite=Strict; Path=/` and JSON `{ "scope": "...", "csrf": "<256-bit>", "expires_in": … }`. The CSRF value lives only in JS memory. Sessions: in-memory map keyed by `SHA-256(id)`, `<= 64`, idle `30 min`, absolute `12 h`, rotated on every login, cleared on shutdown/`DELETE /v1/auth/session`/key revoke. Every `SessionEntry` stores `key_id8: String`; `DELETE /v1/remote/keys/{id8}` immediately evicts **both** the verified-key cache entries **and every active session** whose `key_id8` matches. `remote_keys.last_used_at` is persisted at most **once per `60 s` per `id8`** (written on a cache miss / first use in the window) so polling never churns the SQLite WAL on NAS/SD storage.
- **State-changing requests** (`POST|PUT|PATCH|DELETE`) on the cookie path require header `X-EZDL-CSRF` (constant-time equal to the session's value) **and** an exact `Origin` equal to `--public-origin`; Bearer-path requests are exempt (no ambient credential). **WebSocket** `/v1/events` upgrade: exact `Origin` (when present from a browser) + valid session cookie or Bearer, then subject to the P5 sub-caps.
- **Rate limiting:** per-IP failure bucket 10/min burst → exponential lockout 1 min → 15 min cap (`429` + `Retry-After`); uniform `401 {"error":{"code":"UNAUTHORIZED"}}` for every credential failure; lockout state in memory (restart clears — documented). IP = `peer_addr`, or per P4 behind a trusted proxy.
- **Never:** secret readback (`GET /v1/vault/*` stays unrouted/`405` everywhere), tokens in query strings, tokens in `localStorage`/`sessionStorage`, key/cookie material in logs (`Redacted<T>`), errors echoing input.

## 6. Complete Per-Route Scope Table (deny-by-default; test-enumerated)

Classes: **public** (no credential; rate-limited) · **read** · **control** · **admin** (reachable only with `--remote-admin`) · **local-only** (never routed on the remote listener; reachable only via OS-ACL'd local IPC). A key's scope grants its class and every lower class (`admin ⊃ control ⊃ read`). A route absent from this table is unreachable remotely; a CI test walks `build_router` and fails on any route lacking a row. **P6 jail** applies to every row marked `J`.

| Method + route | Class | Notes |
| :-- | :-- | :-- |
| `POST /v1/auth/session` | public | Origin-exact (P5), rate-limited, P1 size gate, cookie login disabled on plaintext |
| `DELETE /v1/auth/session` | read | logout |
| `GET /v1/auth/session` | read | returns `{scope, expires_in}` (no secrets) |
| `GET /v1/health` | read | includes `insecure` flag |
| `GET /v1/stats` | read | |
| `GET /v1/downloads` | read | |
| `GET /v1/downloads/{id}` | read | |
| `GET /v1/downloads/{id}/peers` | read | **remote callers get counts + per-webseed host only; peer IPs local-only** |
| `GET /v1/history/search` | read | |
| `GET /v1/rules` · `GET /v1/schedule` · `GET /v1/settings` | read | |
| `GET /v1/sidecars` | read | |
| `GET /v1/events` (WS) | read | P5 sub-caps |
| `POST /v1/rules/test` | read | pure evaluation |
| `POST /v1/downloads` | control | `J`; `allow_private_network` forced `false`; `start_paused` ok |
| `POST /v1/protocols/metalink` · `POST /v1/protocols/torrent` | control | `J`; private network forced `false` |
| `POST /v1/media/inspect` · `POST /v1/media/enqueue` | admin | private-address URLs refused; `J` and plain file name on enqueue; requires installed sidecar. Admin because the sidecar follows redirects the daemon cannot check (raised from `control` at M6.7) |
| `POST /v1/downloads/{id}/pause` · `resume` · `cancel` · `verify` | control | |
| `POST /v1/downloads/{id}/refresh` | control | remote callers: `allow_private_network` forced `false` (the stored per-download private flag is ignored); new URL SSRF-validated |
| `POST /v1/downloads/pause-all` · `resume-all` | control | |
| `POST /v1/downloads/{id}/extract` | control | extraction target confined to the job's existing dest |
| `DELETE /v1/downloads/{id}` | control | `delete_file=true` only if the file lies under `--remote-dest-root`, else `403` |
| `PUT /v1/settings` | admin | `J` on `default_dest_dir` |
| `POST /v1/rules` · `PUT /v1/rules/{id}` | admin | `J` |
| `DELETE /v1/rules/{id}` | admin | |
| `PUT /v1/schedule` | admin | |
| `POST /v1/downloads/{id}/relink` | admin | `J`: the target must be a **canonical regular file under `--remote-dest-root`**; symlinks/junctions escaping the root are refused (`400 DEST_OUTSIDE_ROOT`) |
| `DELETE /v1/sidecars/{name}` | admin | removes only daemon-managed files |
| `POST /v1/sidecars/{name}/install` | local-only | runs a caller-named binary (changed from `admin` at M6.7) |
| `GET /v1/postproc/settings` · `PUT /v1/postproc/settings` | admin | a remote update keeps the local `hook`, `av` and `webhooks` |
| `GET /v1/network/settings` · `PUT /v1/network/settings` · `GET /v1/network/interfaces` | admin | host network details |
| `POST /v1/sftp/approve-host-key` | local-only | a pinned key receives the vault password (changed from `admin` at M6.7) |
| `POST /v1/sidecars/{name}/approve-path` | local-only | trusts a host filesystem binary |
| `POST /v1/downloads/{id}/preview` | local-only | launches a local player |
| `POST /v1/power-action` | local-only | suspends/shuts down the host |
| `POST /v1/vault/{kind}` · `DELETE /v1/vault/{kind}` | local-only | write-only; secrets are set via local `ezdl vault` (`docker exec`) |
| `POST /v1/daemon/shutdown` | local-only | containers stop via `SIGTERM` |
| `GET\|POST /v1/remote/keys` · `DELETE /v1/remote/keys/{id8}` | local-only | key management never crosses the network |
| `GET /v1/plugins` · `POST /v1/plugins/install` | local-only | install reads a directory on the host |
| `POST /v1/plugins/{id}/enable` · `disable` · `extract` · `DELETE /v1/plugins/{id}` | local-only | runs or manages host-side code |

## 7. `apps/web` Stack, CSP & Gates (`ADR-029`)

Svelte `5.61.1`, Vite `8.4.4`, TypeScript `~6.0.3`, Vitest `5.1.2`, eslint `10.17.0` / typescript-eslint `8.76.0`, `@tanstack/svelte-virtual 3.14.4` (exact pins, own `package-lock.json`, `npm ci --ignore-scripts`, no `@tauri-apps/*`); tokens from `docs/design/MASTER.md` verified by `check-token-parity.mjs`. `[EMP]` scratch: `14.76 kB` gzip JS, `npm audit` 0, auditor 0 advisories (12 direct / 183 transitive). Budgets: JS gzip `<= 120 KB`, CSS gzip `<= 20 KB`, embedded assets `<= 400 KB`.

CSP (response header): `default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'` + `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`, `Cache-Control: no-store` on API. Assets are embedded via `include_bytes!` from a generated module (no new crate) behind feature `web-ui`. `check-web-security.mjs` rules (each with negative fixtures, shipped in M6.3): `W-1` no `@tauri-apps/*`; `W-2` exact-pinned dependency allow-list, no install-script hooks, registry-only integrity-pinned lockfile; `W-3` no `localStorage`/`sessionStorage`/`indexedDB`/`document.cookie`; `W-4` no `{@html}`/`innerHTML`/`outerHTML`/`insertAdjacentHTML`/`document.write`/`eval`/`new Function`; `W-5` no remote URL literals, CDN, fonts, protocol-relative or `data:` images; `W-6` no `backdrop-filter`/`blur()`/gradients (sources and built CSS); `W-7` size budgets; `W-8` the Rust `WEB_UI_CSP` equals the locked CSP string and the shell has no inline script/style/handler or CSP `<meta>`; `W-9` a single same-origin `fetch` site (`src/lib/api.ts`) that sends `credentials: "same-origin"` and `X-EZDL-CSRF`, no credential in any URL.

## 8. `ezdl-plugin-host` Framed Stdio Protocol v1 (`ADR-032`)

Revised at M6.6 (normative requirements: `specs/wasm-plugin-sdk/spec.md`).

Process model: the daemon re-hashes the installed module, resolves `ezdl-plugin-host` only as a sibling of its own executable (no `PATH` lookup; a link leaving that directory is refused), then spawns `ezdl-plugin-host --module <abs .wasm> --sha256 <hex>` with a cleared environment, stdin/stdout pipes, discarded stderr, a `ProcessTreeGuard` and a `30 s` wall-clock watchdog. The host re-checks the SHA-256 on the bytes it compiles. Signature verification stays in the daemon, so the sandbox links no crypto beyond `sha2`. One process serves one invocation.

Framing: 4-byte little-endian `u32` length + UTF-8 JSON, `1 MiB` cap checked before allocation. Daemon -> host: `invoke`, `http_response` (chunked, 256 KiB raw per chunk), `http_failure`. Host -> daemon: `call` (`http_get`, `log`), `done`. A response over the guest's limit is drained to its last chunk (at most 64) before the next call.

Mediation: plugin requests use the daemon's shared `SecureHttpTransport` (DoH, NIC binding, VPN kill-switch). A capability violation ends the invocation and kills the process tree; the daemon does not wait for the host to act.

Invocation: `post_hook` runs after a completed download for enabled plugins granted `read_completed_metadata`; `extract` runs only through `ezdl plugin extract` (`POST /v1/plugins/{id}/extract`, local-only).

Not implemented in v1: per-process OS memory/CPU limits (Job Object quotas, `rlimit`, seccomp), stderr capture, custom fuel costs, `read_file` capability. The `30 s` watchdog, fuel and the `ResourceLimiter` are the containment bounds.

Why `supervisor` is a cargo feature of the same crate: it keeps one crate for the protocol types on both sides while CI proves the sandbox binary's tree contains no daemon code.

## 9. Non-HTTP `resume` Design (`M6.1`, Phase 5 fold)

Problem `[REPO]`: `resume` re-enters the HTTP lifecycle, so paused/failed Metalink, torrent, SFTP, FTPS and FTP downloads fail with an unsupported-scheme error.

Design:
1. **Non-secret resume descriptor** persisted at enqueue in SQLite `settings` key `dl_resume:{id}` (JSON, versioned): `{"kind":"sftp|ftps|ftp|metalink|torrent","dest_dir","allow_private_network","allow_lan_peers","selected_files","seed_ratio","username":Option<String>,"allow_plaintext_ftp":bool,"payload_sha256":Option<String>}` plus, per kind: SFTP/FTPS/FTP → the **sanitized** `original_url` already stored in `downloads.original_url` (it intentionally strips the `alice@` username, so the **non-secret `username`** is carried in the descriptor, together with `allow_plaintext_ftp`); Metalink → the manifest XML written to `<data>/resume/{id}.meta4` (`0600` on Unix, `<= 1 MiB`, userinfo stripped/rejected, SHA-256 in `payload_sha256`; never stored as a SQLite blob); torrent → the `.torrent` bytes written to `<data>/resume/{id}.torrent` (`0600`, `<= 16 MiB`, SHA-256 in `payload_sha256`). Both payload files are scrubbed on complete/cancel/delete and re-verified against `payload_sha256` before use. **Never** credentials, vault values, cookies or tokens.
2. **Credentials at resume time** from `SecretVault` exactly as at first run (`run_direct_sftp_or_ftps`).
3. **Dispatch:** `resume`/`resume_all` look up `downloads.scheme`; `metalink|torrent|sftp|ftps|ftp` build a `ProtocolJob` from the descriptor and call `start_protocol_job` (same `running` registry, kill-switch, cancel, shutdown paths); HTTP stays on `spawn_download_runner`.
4. **Offsets:** SFTP/FTPS/FTP resume from the `.edpart` length (the clients already support `resume:true` / `resumed_from_offset` `[REPO]`); Metalink with piece hashes and torrent re-verify existing `.edpart`/staged data piece-by-piece and fetch only missing pieces; Metalink without piece hashes restarts that file from zero; `restart_from_zero` always deletes staged data first.
5. **Lifecycle:** `cancel`/`delete` scrub descriptors and resume files; completion deletes them; startup reconciliation moves non-HTTP rows left `Running` after a crash to `Paused` (resumable) instead of leaving them orphaned; the kill-switch path (already `Paused`) becomes resumable.
6. **Tests:** pause → resume → complete for each kind against local mocks; kill-switch pause → resume after interface recovery; descriptor contains no secret (sentinel scan of DB/WAL/SHM/resume dir); corrupted/missing descriptor ⇒ `Failed` with `INTERNAL_ERROR`, never a panic.
UDP tracker fold: `announce_udp_tracker_with_resolver` iterates **all** SSRF-validated `addrs` (first success wins) instead of `addrs[0]`; test with an unreachable first address.

## 10. Packaging (`ADR-031`)

- `docker/Dockerfile` builds from source in digest-pinned stages (`node:22-bookworm-slim` for `apps/web`, `rust:1.100-bookworm` for `ezdl-daemon --features remote,web-ui` and the thin `ezdl`) and copies only the two binaries plus owned `/data` and `/downloads` into the digest-pinned `gcr.io/distroless/cc-debian13:nonroot` runtime: no compiler, shell, package manager, secrets or secret build-args; `USER 65532:65532`; `read_only: true` compatible (`/data`, optional `/tmp` tmpfs); `STOPSIGNAL SIGTERM`; compose `stop_grace_period: 15s`; TLS material as mounted files. The Debian 12 builder (glibc 2.36) guarantees the binaries run on the Debian 13 runtime (glibc 2.41); the build stage fails on any newer symbol or any shared library other than libc/libm/libgcc_s. `PUID/PGID` unsupported (distroless); documented `--user`.
- `packaging/systemd/ezdl-daemon.service` (system): `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`, `PrivateDevices=yes`, `ProtectKernel*=yes`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`, `SystemCallFilter=@system-service`, `ReadWritePaths=`, optional commented `AmbientCapabilities=CAP_NET_RAW`. `ezdl-daemon-user.service` (per user) is lighter: `ProtectSystem=full` and no home-directory or syscall restrictions, because it downloads into the user's home.
- Evidence `[EMP]`: both CI binaries inspected for `GLIBC_` symbols (x86_64 max `2.34`, aarch64 max `2.39`); container matrix in `audit_phase6_gate1.txt` §A.1.

## 11. Budgets & Boundary Gates (`ADR-033`)

Default `ezdl-daemon` `<= 23,000,000 B` (Linux x64); `remote+web-ui` daemon `<= 24,000,000 B`; `ezdl` with `tui+remote` `<= 8,000,000 B`; `ezdl-plugin-host` `<= 4,000,000 B`; OCI image `<= 100 MB` uncompressed; Desktop installers `< 20,000,000 B` with no growth above `0.05 MB` (they shrank about `1 MB` through `panic = "abort"`); idle RSS (remote disabled) `< 25 MB`, (remote enabled, 0 sessions) `< 30 MB` `[UNV→S6.2]`. 6-target banned-crate + single `h3 v0.0.9` + zero-ignore `cargo audit` + `cargo deny` run with and without `--features remote`/`plugins`/`tui`.

## 12. Threat Model (`T29`–`T43`) → Gates

See `docs/architecture/07_SECURITY_THREAT_MODEL.md` §2.8 (authoritative table). Each threat maps to a named automated test in `tasks.md`.

## 13. Open `[UNV]` Items → Spikes

Measured results are in `docs/benchmarks/phase-6-remote-baseline.md`, which also lists what was not measured (ARM NAS calibration for `S6.1`, an image vulnerability scanner for `S6.3`, Windows Terminal / `xterm` for `S6.7`, a `wasmtime` comparison for `S6.10`, OS process quotas for `S6.11`).

`S6.1` Argon2 calibration on NAS-class ARM · `S6.2` remote-enabled idle RSS · `S6.3` debian:12 builder glibc, CA-bundle presence, scanner choice, digest pin · `S6.4` `Secure` cookie behaviour on loopback/localhost · `S6.5` platform verifier + `--pin-sha256` UX · `S6.6` Playwright Chromium + Firefox cookie/CSP · `S6.7` TUI on Windows Terminal/conhost/xterm · `S6.8` `systemd-analyze security` · `S6.9` native arm64 smoke · `S6.10` `wasmi` vs `wasmtime 48.x` benchmark · `S6.11` plugin-host OS limits + `wasmtime` build memory. `U12`/`U13` are covered by `M6.1` tests/CI; `U15` (magnet BEP-9) is out of scope.
