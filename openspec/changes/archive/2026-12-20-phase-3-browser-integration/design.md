# Design: Phase 3 — Browser Integration (MV3 Extension, Native Messaging Host, Smart Refresh)

> **Provenance.** This document is the executable form of `audit_phase3_gate1.txt` (approved 2026-12-20) with the Architect's locked decisions **Q1–Q12** (§1) and seven mandatory patches **P1–P7** (§2) folded in. Evidence tags: `[DOC]` official documentation fetched, `[SRC]` upstream source read, `[3P]` third-party implementation, `[REPO]` this repository, `[EMP]` measured/executed on this machine (Windows 11 x64, Node 22.17.0, npm 10.9.11, rustc 1.100.1), `[UNV]` not verified (each has a named spike/test in `tasks.md`). Raw evidence (scratch builds, manifests, hashes, size measurements, source excerpts) is in Appendix A/B of the Gate 1 audit file and is not duplicated here.
>
> **Gate 2 verification notes (new this session).** (1) Upgraded from `[UNV]` to `[DOC]`: `webRequest` and `cookies` are valid optional permissions in Firefox (MDN `optional_permissions`) and Chrome (its non-optional list is only `debugger, declarativeNetRequest, devtools, geolocation, mdns, proxy, tts, ttsEngine`); `storage.session` is in-memory, 10 MB, cleared on browser stop (MDN); a context-menu click grants `activeTab` on both Chrome (activeTab doc) and Firefox (MDN `activeTab` table). (2) Firefox `DownloadItem` exposes `cookieStoreId` and has no `finalUrl` (MDN). (3) **Correction to patch P4's premise `[EMP]`:** derived structs and internally-tagged enums *already* reject duplicate keys (including the exact frame `{"v":1,"op":"status","op":"start_daemon"}`); the real gaps are **map-typed fields and `serde_json::Value`/untagged shapes, which silently keep the last key (or both case-variants)**. The explicit check in §3.4.2 is specified to close exactly those gaps and the Architect's negative test is kept.

## Context

Phase 1 (daemon/CLI) and Phase 2 (desktop) are archived. The daemon already exposes everything Phase 3 needs: `POST /v1/downloads` (headers in memory only), `GET /v1/downloads?state=AwaitingRefresh`, `POST /v1/downloads/{id}/refresh` with `dm-core` identity verification, `POST /v1/downloads/{id}/cancel`, `DELETE /v1/downloads/{id}`, `GET /v1/events`, and the `SmartRefreshRequired` event `[REPO]`. Phase 3 adds a boundary-clean translator (`ezdl-native-host`), a registrar, and a least-privilege extension.

## Goals / Non-Goals

**Goals:** never lose or break a browser download (fail-open); never expose a secret, path, pipe name, or arbitrary route to web content or to the extension; explicit, reversible, opt-in registration with portable isolation; reproducible, gate-enforced extension builds; keep installers `< 20 MB`.

**Non-Goals:** see `proposal.md` (private windows, Snap/Flatpak/Safari/mobile, modifier-key bypass, nested LinkGrabber packages, `Authorization` by default, LAN allowlists, custom URL schemes, telemetry).

## 1. Locked Decisions (Architect, 2026-12-20)

| # | Decision (locked) |
| :-- | :-- |
| **Q1** | Generate a **dev keypair for unpacked dev/CI builds only**; the dev public `key` is stripped/absent from store release zips (gate **R-13**, because CWS/Edge reject unauthorized `"key"` fields). Firefox gecko ID **`ezdl@easy-download.dev`**. Production CWS/Edge IDs are injected at release time as committed constants. Dev extension IDs in `caller.rs` live behind `cfg(any(debug_assertions, feature = "dev-extension-ids"))` and are **never compiled into `release.yml` production binaries**. |
| **Q2** | `"incognito": "not_allowed"` (valid on Chrome and Firefox) — structural zero-contamination with the permanent SQLite history. |
| **Q3** | Default install = **manual mode** (`downloads`, `nativeMessaging`, `storage`, `contextMenus`, `activeTab`, `scripting`, `alarms`). Auto-capture is opt-in via `optional_permissions: ["webRequest","cookies"]` + `optional_host_permissions: ["<all_urls>"]`. |
| **Q4** | **LinkGrabber v1 in Phase 3** (single-page capture, presets/regex/time-sliced filters, dedup, numeric sequence generator `<= 5,000`, batch send). **Phase 4 keeps** nested packages, clipboard monitor, gallery pagination. `09` amended. |
| **Q5** | Tier A: Chrome, Edge, Firefox. Tier B: Brave (Windows verified locally; macOS/Linux empirically). Tier C best-effort via `--manifest-dir`: Chromium, Vivaldi, Opera, Zen, LibreWolf, Waterfox. Unsupported with explicit diagnostics: Snap, Flatpak, Safari, mobile. |
| **Q6** | Default-deny. `Cookie` via trusted-host list or per-action explicit consent. `Authorization` disabled by default; strictly opt-in per host **and** per-download confirmation. |
| **Q7** | The host **never** sets `allow_private_network`; SSRF-blocked jobs fail open to the browser. |
| **Q8** | `crates/dm-native-host` (lib + `ezdl-native-host` bin) is the **10th** root workspace crate; ADR-009 amended by the ADR-010 addendum. |
| **Q9** | Standard mode copies the host to a stable per-user directory; Portable mode registers `<portable-root>/ezdl-native-host[.exe]` beside `.portable`. |
| **Q10** | Firefox `data_collection_permissions.required = ["none"]` with a clear AMO reviewer disclosure (local app on the same device only; zero remote servers/telemetry); confirm with AMO before public listing. |
| **Q11** | Additive daemon backstop in M3.2 (**G-P3-1**): header denylist + CR/LF/NUL + `32`-header / `16 KiB` limits on `/v1/downloads` and `/refresh`; plus **G-P3-2**: verify/harden cross-origin `Referer` origin-trimming. |
| **Q12** | `minimum_chrome_version: "120"` for Chromium (**strictly omitted** from the Firefox manifest via conditional WXT config, gate **R-14**); Firefox `strict_min_version: "140.0"` (`gecko_android.strict_min_version: "142.0"` — approved M3.1 deviation matching `data_collection_permissions`). |
| **Deviation** | Modifier-key bypass (`Alt`/`Ctrl+Alt`) is replaced by a global toggle, a per-site toggle, and a **10 s one-shot "Bypass next download"** (popup button / `commands` shortcut), preserving **zero persistent content scripts**. |

## 2. Mandatory Gate-2 Patches (P1–P7) — where each lives

| Patch | Requirement | Incorporated in |
| :-- | :-- | :-- |
| **P1** | `effectiveUrl(item) = (item.finalUrl && item.finalUrl.length > 0) ? item.finalUrl : item.url` (Chrome `finalUrl` may be `""`; Firefox has none); on Firefox use `item.cookieStoreId` first, then the tab's store | §6.1 facts, §6.3 rule 4, §6.4, §6.5, §7.2 (2) and (6) |
| **P2** | Session-scoped `abort_handoff { id }` restricted to unconfirmed ids from this host session; every fail-open after `enqueue` aborts the daemon job before leaving/resuming the browser copy; saturated queues ⇒ `queue_full`/non-committable `Queued` ⇒ immediate fail-open | §3.4 request table, §3.4.1, §6.5, §6.6 |
| **P3** | `start_paused: bool` allowed on `enqueue` (needed by LinkGrabber), other privileged fields still non-forwardable; `start_paused` rejected for `source: "intercept"` | §3.4, §3.4.1, §8.3 |
| **P4** | Explicit duplicate-key check in `frame.rs` with the negative test for `{"v":1,"op":"status","op":"start_daemon"}`; verified serde behaviour recorded | §3.4 framing table, §3.4.2 |
| **P5** | `caller.rs`: tolerant `argv[1..]` scan, reject missing/unknown/multiple origins; `--extension-id` never weakens release allowlists; `ezdl-native-host.json`: Unix owner + `mode & 0o022 == 0`, `canonicalize()` then filename check | §3.5, §5.3 |
| **P6** | Extension validates `referrer` is `http(s)` (and `<= 8 KiB`) before `tabs.create({url})` | §8.4 step 2 |
| **P7** | Gates R-13 (no `key` in store zips) and R-14 (no `minimum_chrome_version` in Firefox); M3.4 plan for `check-tauri-security.mjs` (two `externalBin`s + four `native_host_*` commands, forbidden crates kept) | §9.3, `tasks.md` M3.1/M3.4 |


---

## 3. ADR-010 — NATIVE MESSAGING HOST ARCHITECTURE (`crates/dm-native-host` → `ezdl-native-host`)

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated) · **Amends:** ADR-009 (acyclic 9-crate workspace → 10 crates) · **Refines:** `06_DAEMON_IPC_AND_CLI_CONTRACT.md` §5.1 (which already promised "an ultra-thin Rust binary depending ONLY on `dm-protocol` + `dm-ipc` client") `[REPO]`.

### 3.1 Verified platform constraints (these *force* the architecture)

| Fact | Evidence |
| :-- | :-- |
| The manifest has `name`, `description`, `path`, `type: "stdio"`, and `allowed_origins` / `allowed_extensions`. **There is no `args` field**; the browser supplies argv itself. | `[DOC chrome-nm]`, `[DOC mdn-manifests]` |
| Chrome: `argv[1]` = caller origin (`chrome-extension://<id>/`). On Windows Chrome also passes `--parent-window=<hwnd>` (**0 when the caller is a service worker**). Firefox: `argv[1]` = full path to the app manifest, `argv[2]` = add-on ID (Firefox ≥ 55). | `[DOC chrome-nm]`, `[DOC mdn-nm]` |
| `path` must be **absolute on Linux/macOS**; on Windows it may be relative to the manifest. Chrome starts the host with its working directory set to the host binary's directory. | `[DOC chrome-nm]`, `[DOC mdn-manifests]` |
| Framing: each message is UTF-8 JSON preceded by a 32-bit length **in native byte order**. **Host→browser max 1 MB** (Chrome); browser→host max **64 MiB** (Chrome) / 4 GB (MDN). | `[DOC chrome-nm]`, `[DOC mdn-nm]` |
| `runtime.connectNative()` keeps the host alive until the port is destroyed; `sendNativeMessage()` spawns **a new host process per message** (only the first host message is the response). | `[DOC chrome-nm]` |
| Windows/Chrome: `.exe` hosts are launched **directly** (`LaunchNativeExeDirectly`), console-subsystem exes are started **hidden** (`start_hidden = true`); any other extension (e.g. `.bat`) is launched **through `cmd.exe`** (`LaunchNativeHostViaCmd`). | `[SRC launch_context_win.cc:262-283]` |
| Firefox: host stderr is redirected to the browser console; on Linux/macOS the browser sends `SIGTERM` then `SIGKILL`; on Windows the host is put in a Job object and killed with the browser. | `[DOC mdn-nm]` |
| Host `name` regex: `^\w+(\.\w+)*$` (Firefox) / lowercase alnum, `_`, `.` with no leading/trailing/double dot (Chrome). | `[DOC]` |

### 3.2 Options evaluated

| Option | Verdict | Evidence |
| :-- | :-- | :-- |
| **A. Dedicated tiny crate/binary `dm-native-host` → `ezdl-native-host`** | **RECOMMENDED** | Matches the already-locked `06 §5.1` design; zero CLI-parser surface; independent size/boundary gates. |
| B. `ezdl native-host` subcommand of the existing CLI | Rejected | The manifest cannot pass `native-host` as an argument; the browser would run `ezdl <origin>` / `ezdl <manifest> <id>`, so the CLI would need a "first arg looks like an origin" hack inside `clap` parsing, bringing `clap` (and its help/usage text paths on stdout, which would corrupt the framed stream) into a process whose stdout must carry *only* frames. `ezdl.exe` (dist) is already 2,625,536 B `[EMP, docs/benchmarks]`; the host prototype is 987,136 B. |
| C. Wrapper scripts (`.bat` / `.sh`) that exec a CLI | Rejected | Chrome launches non-`.exe` hosts via `cmd.exe` `[SRC]`; quoting/encoding hazards; cannot select portable mode (no args); `.bat` also trips AV heuristics `[UNV]`. |
| D. Make `ezdl-daemon` itself speak Native Messaging | Rejected | Browser lifetime would own the daemon (Chrome kills/restarts hosts with ports); violates daemon-first/headless design and the "UI crash never kills a download" rule from Phase 2. |

### 3.3 Decision — crate shape and boundaries

```text
crates/dm-native-host/                 (10th root-workspace member; edition 2024, MSRV 1.95, MIT OR Apache-2.0)
  src/lib.rs            re-exports; #![deny(unsafe_code)] except nothing (no unsafe in this crate)
  src/frame.rs          u32-LE length-prefixed JSON framing + limits (pure, no I/O deps; fuzzed)
  src/protocol.rs       typed request/response/event enums, #[serde(deny_unknown_fields)], native_protocol_version = 1
  src/sanitize.rs       URL / header / consent policy (pure; proptest + fuzz)
  src/caller.rs         argv origin / gecko-id verification against compiled-in allowlist
  src/session.rs        request router over a `DaemonApi` trait (real impl = dm_ipc::IpcClient; test impl = mock)
  src/register/         manifest rendering + per-browser target table + planned-write disclosure (pure); Windows registry I/O via dm-platform
  src/bin/ezdl-native-host.rs   ~60 lines: argv -> caller check -> current-thread tokio -> session::run(stdin, stdout)
```

- **Allowed dependencies (exhaustive):** `dm-ipc` (`default-features = false, features = ["client"]`), `dm-protocol`, `dm-platform`, `serde`, `serde_json`, `tokio` (features `rt`, `io-util`, `io-std`, `time`, `sync`, `macros`), `url` (already in the `dm-ipc` client tree), `thiserror`. **No new third-party crate is required** `[EMP: prototype tree = 139 crates, all already in the root lockfile]`.
- **Forbidden (CI-asserted on all 6 Tier-1 targets, like `desktop-supply-chain`):** `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `rusqlite`, `rustls`, `axum`, `hyper-rustls`, `aws-lc-rs`, `tauri`, `wry`, `dm-core`, `dm-db`, `dm-net`, `dm-storage`, `clap`. **Measured: 0 matches for 12 of these names on all 6 targets** `[EMP A.4]`.
- **No `unsafe`, no `unwrap`/`expect`/`panic` in non-test code** (workspace lints `unsafe_code = "deny"`, `clippy::unwrap_used = "deny"` already apply `[REPO Cargo.toml:95-110]`; `clippy::print_stdout = "deny"` is a *new* per-crate lint for this crate). The Windows registry FFI is **not** in this crate: it lives in `dm-platform` (the project's isolated OS-FFI boundary) behind a safe function; this needs one extra `windows-sys` *feature* flag `Win32_System_Registry` in the root `Cargo.toml` (feature on an existing crate, no new crate; the current feature list has no registry feature `[REPO Cargo.toml:78-88]`).
- **Process model:** one blocking reader thread parses frames from stdin and feeds a bounded `mpsc`; a single writer task owns stdout (so frames never interleave); stdin EOF ⇒ flush ⇒ exit `0`. **Nothing except frames is ever written to stdout** (a stray `println!` corrupts the stream; enforced by a clippy `print_stdout = "deny"` lint on this crate + a test that runs the binary and asserts stdout contains only well-formed frames). stderr carries terse non-secret diagnostics only.

### 3.4 Wire protocol v1 (framing + schema)

**Framing (`frame.rs`)**

| Rule | Value | Reason |
| :-- | :-- | :-- |
| Length prefix | 4 bytes, **little-endian `u32`** (a `compile_error!` on big-endian targets; the spec says "native byte order" and every Tier-1 target is little-endian) | `[DOC]`; also avoids silent mismatch on exotic targets |
| **Inbound** max frame | **2 MiB** (`MAX_IN = 2_097_152`), checked **before any allocation**; a larger prefix ⇒ write one `error{frame_too_large}` frame and exit non-zero | Chrome allows 64 MiB inbound `[DOC]` — an attacker-controlled prefix must not drive allocation. 2 MiB equals the daemon's `MAX_IPC_BODY_BYTES` `[REPO server.rs:33]`, so any accepted frame can be forwarded without a second limit. |
| **Outbound** max frame | **512 KiB** (`MAX_OUT = 524_288`); lists are paginated (`next_cursor`) | Chrome hard-caps host→browser at 1 MB `[DOC]`; 2× margin |
| Zero-length frame | rejected (`error{empty_frame}`) | |
| Stalled partial frame | 10 s read deadline once a prefix has been read ⇒ exit non-zero | prevents a half-open pipe pinning a host forever |
| JSON | UTF-8 only; `serde_json` default recursion limit (128). **Duplicate object keys are rejected at any depth before typed decoding** by `frame.rs::reject_duplicate_keys` (see 3.4.2). Requests are decoded **only** into `#[serde(deny_unknown_fields)]` structs / internally-tagged enums — never `serde_json::Value`, untagged enums, or `#[serde(flatten)]` | |
| Every message | carries `"v": 1` (`native_protocol_version`) ; unknown `v` ⇒ `error{unsupported_version, supported:[1]}` | |

**Requests** (`rid: u32` correlates the response; all structs `#[serde(deny_unknown_fields)]`):

| `op` | Purpose | Payload (summary) | Notes |
| :-- | :-- | :-- | :-- |
| `hello` | handshake | `{client:{kind:"chrome"\|"firefox", ext_version}}` → `{host_version, native_protocol_version, api_version, daemon:{state:"online"\|"offline", version?, portable?}}` | **Never** returns paths, tokens, or pipe names. Never spawns the daemon. |
| `status` | popup/badge data | → `{active_downloads, global_bps, awaiting_refresh_count, queued}` | built from `GET /v1/health` + `GET /v1/downloads?state=…` |
| `enqueue` | start downloads | `{source:"intercept"\|"context_menu"\|"linkgrabber", start_paused?:bool, items:[{url, referrer?, title?, filename_hint?, size_hint?, mime_hint?, headers?:{…}, consent:{cookies:bool, authorization:bool}}]}` ≤ **500 items** → `{accepted:[{index,id,state,dedup?}], rejected:[{index,code}]}` | Host **builds `EnqueueRequest` itself**; it can set only `url, referrer_url, source_title, headers (sanitized), filename (hint, sanitized), tags:["browser:<kind>"]` and the safe boolean **`start_paused`** (rejected with `invalid_request` when `source == "intercept"`, because a paused job can never be committed). It **never forwards** `dest_dir`, `proxy`, `allow_private_network`, `max_bps`, `max_conns`, `priority_mode`, `expected_checksum`. For `source == "intercept"` the host first checks concurrency (`GET /v1/health.active_downloads` vs cached `max_concurrent_downloads` from `GET /v1/settings`) and answers `queue_full` **without creating a job** when saturated; if a job is nevertheless returned in state `Queued` the item is flagged `committable:false`. **Only `source == "intercept"` enqueues** add their created ids to the session's in-memory **`uncommitted_handoffs` set**. `context_menu` and `linkgrabber` enqueues are *committed on creation* (never registered), so the `20 s` idle port close or a session end can never abort a manual or LinkGrabber download; `refresh` never registers an existing `AwaitingRefresh` download either (it operates on a pre-existing job the host did not create). |
| `confirm` | commit-after-confirm probe (ADR-013) | `{id, commit?:bool}` → `{state, downloaded_bytes, committable, error?}` (single `GET /v1/downloads/{id}`) | with `commit:true` and `committable` (state `Running` with `downloaded_bytes > 0`, or `Verifying`/`Finalizing`/`Completed`) the host **removes the id from the uncommitted set — the single commit point**; otherwise it returns the state without committing |
| `abort_handoff` | undo an unconfirmed hand-off (ADR-013 §6.5) | `{id}` → `{aborted:true}` or `error{not_abortable}` | **Only** for ids in this session's `uncommitted_handoffs` set (i.e. created by a still-unconfirmed `source:"intercept"` enqueue). Performs `POST /v1/downloads/{id}/cancel {delete_partial:true}` then `DELETE /v1/downloads/{id}` (removes the permanent-history row). Ids created by another session/the desktop/the CLI, or already committed, are refused (`not_abortable`). On stdin EOF / session end the host aborts every remaining `uncommitted_handoffs` id before exiting (manual/LinkGrabber/refresh jobs are never in the set, so they are never aborted). |
| `list_attention` | Smart Refresh | `{}` → `[ {id, filename, referrer?, original_host} ]` from `GET /v1/downloads?state=AwaitingRefresh` | `original_url` is reduced to **host only** for display; full URL stays daemon-side |
| `refresh` | 1-Click Smart Refresh | `{id, new_url, referrer?, headers?, consent}` → `{verified_by, state}` or `{error:{code:"refresh_identity_mismatch"…}}` | maps to `POST /v1/downloads/{id}/refresh` unchanged; identity check stays in `dm-core` |
| `pause_all` / `resume_all` | popup actions | `{}` → `{affected}` | |
| `subscribe` / `unsubscribe` | badge updates | `{}`; host opens **one** `/v1/events?interval_ms=1000` WebSocket per host process | consumes 1 of `MAX_WS_SUBSCRIBERS = 32` `[REPO]` |
| `start_daemon` | **user-gesture only** (popup button) | `{}` → `{state}` | the *only* way the host spawns the daemon (see 3.5) |

**Events (host → extension, unsolicited):** `daemon_state{online|offline}`, `attention{count, items≤5}`, `summary{active, global_bps}` (≤ 1 Hz). `Lagged` from the daemon ⇒ host resyncs and emits a fresh `summary`.

**Errors:** `{ok:false, error:{code, message}}`; `code` ∈ a closed enum (`invalid_request`, `invalid_url`, `unsupported_scheme`, `too_many_items`, `header_rejected`, `queue_full`, `not_abortable`, `daemon_offline`, `daemon_error{http,code}`, `frame_too_large`, `unsupported_version`, `rate_limited`, `internal`); `message` is a fixed English string per code — **never** an echo of attacker-controlled text, a path, a pipe name, or a token (same `public_reason` discipline as `apps/desktop/src-tauri/src/daemon.rs` `[REPO]`).

#### 3.4.1 Native Messaging protocol v1 — normative JSON schema

All frames are UTF-8 JSON objects. `v` is always the integer `1`. Strings are limited as stated; `?` marks an optional field; every struct rejects unknown fields; ids (`id`) are the daemon's UUID strings validated with the same 8-4-4-4-12 hex rule as `apps/desktop/src-tauri/src/validate.rs` `[REPO]`; `rid` is the caller's `u32` request correlation id.

**Envelope (extension → host):** `{ "v": 1, "rid": <u32>, "op": "<name>", …op fields }`
**Success (host → extension):** `{ "v": 1, "rid": <u32>, "ok": true, …result fields }`
**Failure:** `{ "v": 1, "rid": <u32|null>, "ok": false, "error": { "code": "<closed enum>", "message": "<fixed English string>" } }` (`rid:null` when the request could not be parsed)
**Event (unsolicited):** `{ "v": 1, "event": "<name>", …fields }`

| `op` | Request fields (types / limits) | Success fields |
| :-- | :-- | :-- |
| `hello` | `client: { kind: "chrome"\|"firefox", ext_version: string ≤ 32 }` | `host_version: string`, `native_protocol_version: 1`, `api_version: u32`, `daemon: { state: "online"\|"offline", version?: string, portable?: bool }` |
| `status` | — | `active_downloads: u32`, `queued: u32`, `global_bps: u64`, `awaiting_refresh: u32`, `max_concurrent?: u32` |
| `enqueue` | `source: "intercept"\|"context_menu"\|"linkgrabber"`, `start_paused?: bool` (**not** with `intercept`), `items: [Item]` (1..=500) | `accepted: [{ index: u32, id: string, state: string, committable: bool, dedup?: { existing_id: string, kind: string } }]`, `rejected: [{ index: u32, code: <error code> }]`, `dropped_headers: u32` |
| `confirm` | `id: string`, `commit?: bool` (default `false`) | `state: string`, `downloaded_bytes: u64`, `committable: bool`, `committed: bool` |
| `abort_handoff` | `id: string` | `aborted: true` (else error `not_abortable`) |
| `list_attention` | `cursor?: string ≤ 128` | `items: [{ id, filename ≤ 255, host ≤ 255, referrer?: string ≤ 8192 (http/https only), age_secs: u64 }]` ≤ 50 per page, `next_cursor?: string` |
| `refresh` | `id: string`, `new_url: string`, `referrer?: string`, `headers?: Headers`, `consent: Consent` | `verified_by: "etag"\|"block0_blake3"\|"restart_from_zero"`, `state: string` — or `error{ code: "daemon_error", http: 409, daemon_code: "RefreshIdentityMismatch" }` |
| `pause_all` / `resume_all` | — | `affected: u32` |
| `subscribe` / `unsubscribe` | — | `{}` (host opens/closes one `/v1/events?interval_ms=1000` WebSocket) |
| `start_daemon` | — | `state: "online"\|"offline"` (user-gesture only; trust rules in 3.5) |

`Item = { url: string ≤ 8192, referrer?: string ≤ 8192, title?: string ≤ 512, filename_hint?: string ≤ 255, size_hint?: u64, mime_hint?: string ≤ 127, headers?: Headers, consent: Consent }`
`Headers = { "<name>": "<value>", … }` (object; ≤ 5 entries; names are RFC 7230 tokens; names compared case-insensitively for duplicates)
`Consent = { cookies: bool, authorization: bool }`

**Events:** `daemon_state { state: "online"\|"offline" }`, `attention { count: u32, items: [≤ 5 of the list_attention item shape] }`, `summary { active: u32, global_bps: u64 }` (≤ 1 Hz). On a daemon `Lagged` the host resyncs and emits a fresh `summary`/`attention`.

**Error codes (closed):** `invalid_request`, `invalid_url`, `unsupported_scheme`, `too_many_items`, `header_rejected`, `queue_full`, `not_abortable`, `daemon_offline`, `daemon_error` (`http: u16`, `daemon_code: string`), `frame_too_large`, `empty_frame`, `unsupported_version` (`supported: [1]`), `rate_limited`, `internal`.

**Examples (valid):**
```json
{"v":1,"rid":7,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/a.iso","referrer":"https://example.com/get","title":"a.iso","size_hint":734003200,"consent":{"cookies":false,"authorization":false}}]}
{"v":1,"rid":7,"ok":true,"accepted":[{"index":0,"id":"0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b","state":"Probing","committable":false}],"rejected":[],"dropped_headers":0}
{"v":1,"rid":8,"op":"confirm","id":"0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b","commit":true}
{"v":1,"rid":8,"ok":true,"state":"Running","downloaded_bytes":4194304,"committable":true,"committed":true}
{"v":1,"rid":9,"op":"abort_handoff","id":"0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b"}
```
**Examples (rejected as `invalid_request` before any daemon call):** `{"v":1,"op":"status","op":"start_daemon"}` (duplicate key), `{"v":1,"rid":1,"op":"enqueue","source":"linkgrabber","items":[{"url":"https://a.test/x","dest_dir":"C:/","consent":{"cookies":false,"authorization":false}}]}` (unknown field), `{"v":1,"rid":2,"op":"enqueue","source":"intercept","start_paused":true,"items":[…]}` (`start_paused` with `intercept`).

#### 3.4.2 Duplicate-key rejection (Architect patch P4) — verified behaviour and the explicit check

**Empirical check (this session, `serde 1` / `serde_json 1`, scratch crate outside the repo):**

| Input | Type | Result |
| :-- | :-- | :-- |
| `{"v":1,"op":"a","op":"b"}` | struct with `deny_unknown_fields` | **Error** `duplicate field \`op\`` |
| `{"v":1,"op":"status","op":"start_daemon"}` | internally tagged enum (`tag = "op"`) | **Error** `duplicate field \`op\`` |
| `{"op":"status","v":1,"v":2}` | internally tagged enum | **Error** `duplicate field \`v\`` |
| `{"headers":{"Cookie":"a","Cookie":"b"}}` | `BTreeMap<String,String>` | **Accepted, last wins** (`Cookie = b`) |
| `{"headers":{"Cookie":"a","cookie":"b"}}` | `BTreeMap<String,String>` | **Accepted, both kept** (distinct keys) |
| `{"op":"status","op":"start_daemon"}` | `serde_json::Value` | **Accepted, last wins** |

So the Architect's concern is real for **maps, `Value`, and (by extension) untagged/flattened shapes**, while derived structs and internally-tagged enums already reject duplicates (including the example frame). The spec therefore does **not** rely on derive behaviour: `frame.rs` implements `reject_duplicate_keys(&[u8]) -> Result<(), FrameError>` as a mandatory step between UTF-8 validation and typed decoding.

- **Algorithm (≈ 45 lines, zero new crates):** a single-pass recursive-descent scan of the JSON bytes (depth-limited to 128, same as `serde_json`); for each object it keeps a `HashSet<String>` of **decoded** keys; each key string token is delimited by honouring `\\` escapes and then decoded with `serde_json::from_slice::<String>` on exactly that token so `"op"` and `"\u006fp"` collide; a repeated key at the same object ⇒ `FrameError::DuplicateKey` ⇒ `error{invalid_request}`. Arrays and nesting are traversed; numbers/literals are skipped by token class (the scan never evaluates values, so it cannot disagree with `serde_json` about validity — the typed decode that follows is still authoritative for syntax).
- **Defence in depth:** requests never decode into `Value`/untagged/`flatten` (a review rule backed by a `grep` unit test over `src/protocol.rs`), and `sanitize.rs` rejects case-insensitive duplicate header names (`Cookie`/`cookie` ⇒ `header_rejected`).
- **Mandatory negative tests (`frame.rs`/`protocol.rs`):** (1) `{"v":1,"op":"status","op":"start_daemon"}` ⇒ `invalid_request`, neither op executed; (2) nested duplicate in `headers`; (3) escaped duplicate `"op"` vs `"\u006fp"`; (4) duplicate inside an array element object; (5) valid frames with the *same key in different objects* are accepted; (6) property test: for random JSON objects with a forced duplicate the scan rejects, without it the scan accepts exactly what `serde_json` accepts; (7) fuzz target `fuzz_native_frame` includes this step.

### 3.5 Caller verification, daemon adoption, lifetimes

- **Caller check (defence in depth; `caller.rs`).** The browser already enforces `allowed_origins`/`allowed_extensions` before launching. The host additionally parses `argv[1..]` **before reading stdin**:
  - **Chromium:** collect every argument; accept `--parent-window=<decimal digits>` (Windows; value `0` for service workers) **in any position**; require **exactly one** other argument and it MUST match `^chrome-extension://[a-p]{32}/$` and be in the compiled-in allowlist. Missing origin, unknown ID, two or more origins (even identical), any other flag/argument ⇒ exit `3`.
  - **Firefox:** exactly two non-flag arguments: `argv[1]` an existing file ending `.json`, `argv[2]` equal to the compiled-in gecko ID (`ezdl@easy-download.dev`). Anything else ⇒ exit `3`.
  - **Dev IDs:** the dev-key-derived Chromium ID is an item in `#[cfg(any(debug_assertions, feature = "dev-extension-ids"))] const DEV_EXTENSION_IDS`. It is attribute-gated (not `cfg!`) so the string is **absent** from `dist`-profile binaries; `release.yml` builds without the feature and a gate asserts the string is not in the binary (`strings`/byte search). Production CWS/Edge IDs are committed constants in `src/ids.rs`, updated by a reviewed PR when listings exist.
  - **`--extension-id` (registrar flag) never weakens a release allowlist:** the registrar accepts it only in builds with `dev-extension-ids`/`debug_assertions`; a release `ezdl` refuses any value not already in the compiled list. (A same-user local process can already read `daemon.token` and use the CLI; the check binds the host to *our* extension even if a manifest were mis-registered.)
- **Daemon adoption** uses exactly the Phase 1/2 logic: `dm_platform::resolve_app_dirs(None, current_exe)` (so a host copy sitting next to `.portable` is automatically portable — Native Messaging cannot pass `--portable`) → `IpcClient::from_app_dirs` → `GET /v1/health`.
- **Spawning is opt-in:** `auto_start_daemon` defaults to **false**; `hello`/`status` never start anything; `start_daemon` (explicit popup click) uses `dm_platform::spawn_detached_background` with the daemon path recorded at install time in a side-by-side `ezdl-native-host.json`. **Trust boundary for that file (P5):** (1) size `<= 4 KiB`, schema `{ "schema": 1, "daemon_exe": "<abs path>" }` with `deny_unknown_fields` and no duplicate keys; (2) on **Unix** the file and its directory must be owned by the current effective UID and have `mode & 0o022 == 0` (not group/world-writable) and the file must not be a symlink; (3) the path is `std::fs::canonicalize`d **first**, then the canonical file name must equal `ezdl-daemon` (`ezdl-daemon.exe` on Windows) and `is_file()` must hold; (4) any failure ⇒ `internal` error, nothing spawned. Rationale: browsers start hosts at login/restore; auto-spawning would make "open Chrome" start a download engine.
- **Interception latency budget:** the extension gives the host **1.5 s** to answer `enqueue`; slower ⇒ treat as offline ⇒ fail open (ADR-013). The host therefore connects to the daemon with a 1 s connect timeout and never blocks stdin handling on a daemon call (each request is handled in its own task; responses are matched by `id`).
- **Rate limit:** token bucket 20 `enqueue` requests/s per host process (`rate_limited`), bounded in-flight 8.

### 3.6 Installer / size budget impact (measured)

Prototype = the real dependency set + a 40-line framing loop that calls `IpcClient::health()`, built with the root `dist`-style profile (`lto="fat"`, `codegen-units=1`, `strip="symbols"`), Windows x64 `[EMP A.3]`:

| Metric | Value |
| :-- | ---: |
| Raw executable | **987,136 B** |
| deflate-9 | 411,454 B |
| LZMA-9 | 333,940 B |
| Unique crates (`cargo tree -e normal`) | 139 |
| Comparison: `ezdl.exe` (CLI) / `ezdl-daemon.exe` / `ezdl-desktop.exe` (dist/release) | 2,625,536 / 13,551,616 / 4,661,248 B `[REPO benchmarks + EMP ls]` |

Projected growth if bundled as a Tauri `externalBin` next to the daemon (baseline from `docs/benchmarks/phase-2-desktop-baseline.md §1`, live release run `50577973567` `[REPO]`), using the **deflate** figure +0.41 MB as the conservative bound:

| Platform | Current | Projected | Gate | Headroom after |
| :-- | ---: | ---: | :-- | ---: |
| Windows x64 NSIS / MSI | 5,946,377 / 8,122,368 | ≈ 6.36 / 8.53 MB | < 20 MB | ≥ 11.4 MB |
| macOS arm64 / x64 DMG | 7,453,528 / 8,055,966 | ≈ 7.87 / 8.47 MB | < 20 MB | ≥ 11.5 MB |
| Linux x64 deb / rpm | 9,154,520 / 9,159,916 | ≈ 9.57 / 9.57 MB | < 20 MB | ≥ 10.4 MB |
| Linux ARM64 deb / rpm | 8,746,916 / 8,750,145 | ≈ 9.16 / 9.16 MB | < 20 MB | ≥ 10.8 MB |
| Linux AppImage x64 / ARM64 | 87,017,976 / 84,806,152 | ≈ 87.4 / 85.2 MB | < 120 MB (separate cap) | ≥ 32 MB |

Non-Windows sizes are *projections*, not measurements `[UNV]` → M3.4 re-measures in the live `release.yml` dry run. The size gate stays unchanged.

### 3.7 Risks & verification

- *Risk:* a stray byte on stdout corrupts the stream → clippy deny + stdout-purity test. *Risk:* Chrome's 1 MB host→browser cap → 512 KiB self-limit + pagination test with 5,000 `AwaitingRefresh` rows. *Risk:* Windows console host appears for Firefox `[UNV]` (Chrome starts console exes hidden `[SRC]`; Firefox behaviour not verified; Firefox is not installed on this machine) → verified on the CI Windows runner + manual in M3.4; fallback = build the host with `windows_subsystem = "windows"` (stdio handles still work because the browser passes pipes).
- **Tests (M3.2):** frame round-trip/negative unit tests; `proptest` for length-prefix parsing (never allocates > cap, never panics); new `cargo-fuzz` target `fuzz_native_frame` (the existing 6 targets live in `fuzz/fuzz_targets/` `[REPO]`); real-process integration test: spawn `ezdl-native-host`, drive frames over its stdio against a real `ezdl-daemon` in portable mode; mock-daemon unit tests via the `DaemonApi` trait.

---

## 4. ADR-011 — EXTENSION BUILD STACK, CROSS-BROWSER TARGETS & SUPPLY-CHAIN POLICY

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated) · Locks: **WXT 0.21.5 + Svelte 5 + Vite 8.4.4 + TypeScript ~6.0.3**, `apps/extension/` with its **own** `package.json`/`package-lock.json` (no npm workspace coupling with `apps/desktop`).

### 4.1 Candidates (registry data queried today; licenses from the registry `license` field)

| Candidate | Version | License | Notes |
| :-- | :-- | :-- | :-- |
| **WXT** | **0.21.5** | MIT | `engines.node >= 22` ✔ (repo pins `>=22.12`); peers `vite ^6.3.4 \|\| ^7 \|\| ^8.0.0-0` ✔ for 8.4.4; `web-ext`, `eslint`, `typescript` peers are **optional** `[DOC npm peerDependenciesMeta]`. Already named in ADR (`03` tools table "ADOPT (Phase 3) WXT 0.21.5, MIT") `[REPO 03:134]`. |
| `@wxt-dev/module-svelte` | 2.0.5 | MIT | peers `wxt >=0.18.6`, `svelte >=5` |
| `vite-plugin-web-extension` | 4.5.1 | MIT | no Firefox MV3 auto-manifest/zip/sources features; we'd hand-roll manifest + zip + AMO sources |
| `@crxjs/vite-plugin` | 3.0.0 | MIT | Chrome-centric (the installed `extension-create` skill also targets CRXJS for Chrome only) |
| Plasmo | 0.90.5 | MIT | opinionated framework with its own runtime/telemetry surface; heavier tree |
| `webextension-polyfill` | 0.12.0 | **MPL-2.0** | **Rejected as a shipped dependency**: MPL-2.0 file-level copyleft in the *shipped bundle*; WXT's own `@wxt-dev/browser` (MIT) provides the `browser` namespace instead. |
| `web-ext` (Mozilla lint/run) | 10.10.0 | MPL-2.0 | **Dev/CI tool only (never bundled)**; used for `web-ext lint` of the Firefox build; license risk is zero for shipped artifacts. |

### 4.2 Empirical results (scratch project **outside the repo**, `[EMP A.1]`)

- Candidate tree `{wxt 0.21.5, @wxt-dev/module-svelte 2.0.5, svelte 5.62.0, vite 8.4.4, typescript ~6.0.3, vitest 5.1.2, @types/chrome 0.3.10}` → **184 packages, `npm audit`: 0 vulnerabilities**, licenses: MIT 141, BSD-2 13, **MPL-2.0 12 (all `lightningcss*` platform packages; build-time only via Vite, same as the already-accepted desktop finding F3)**, ISC 9, Apache-2.0 6, BSD-3 3. **Only one package has an install script: `fsevents` (optional, macOS).**
- `npm ci --ignore-scripts` ⇒ clean install; `wxt prepare`, `wxt build -b chrome`, `wxt build -b firefox --mv3`, `wxt zip -b firefox --mv3` all succeeded with scripts disabled.
- **Trap (verified):** `wxt build -b firefox` (no flag) outputs **`firefox-mv2`** and strips `optional_host_permissions`; `--mv3` is mandatory. CLI help confirms `--mv3 / --mv2` flags.
- Generated manifests: Chrome has `background.service_worker`; Firefox MV3 has `background.scripts` (event page) + `browser_specific_settings.gecko` incl. `data_collection_permissions`; both keep `incognito:"not_allowed"` and `optional_host_permissions` (Firefox only in MV3) `[EMP A.2]`.
- **Reproducibility:** two clean builds of `wxt zip -b firefox --mv3` produced a **byte-identical extension zip** (`sha256 c816764c…0100` both runs) but **different `-sources.zip` hashes** (`a901ae57…` vs `4c647a2c…`) → the extension artifact is deterministic; WXT's sources zip is not (timestamps/ordering suspected `[UNV]`). AMO re-builds from sources and compares the *extension* output, not the sources-zip bytes `[UNV: AMO process described from memory — confirm in M3.5]`; to remove doubt, M3.5 produces the AMO sources archive with `git archive` (deterministic) + a pinned `BUILD.md`. Cross-OS determinism (Windows vs Linux CI) not tested `[UNV]`; **the CI Linux build is canonical.**
- WXT package sets `package.json "version"` into the *sources* zip name (`…-0.0.0-sources.zip` while the extension was `0.0.1`): keep `package.json` version == manifest version.

### 4.3 Supply-chain analysis (`supply-chain-risk-auditor` run on the candidate lockfile, Appendix B)

No advisory on any of 7 direct deps or 175 verified transitive packages; `wxt`/`@wxt-dev/module-svelte` publish with provenance, no install scripts; **findings worth recording:** `@types/chrome` — single human publisher (types only, dev dep); `vite` Scorecard Binary-Artifacts 1/10 (same as desktop F5); `wxt` effectively single-maintainer (`_aklinker1` publishes) → **bus-factor risk** (mitigation: exact pins, lockfile review on bump, build is reproducible-from-source so a fork is feasible); `@wxt-dev/module-svelte` 17,719 downloads/week (low volume).

### 4.4 Decision

1. `apps/extension/` (WXT, entrypoints: `background.ts`, `popup/` (Svelte), `options/` (Svelte), `linkgrabber/` (Svelte, extension page)), `engines {node ">=22.12", npm ">=10.9"}`, `npm ci --ignore-scripts` only, exact pins (no `^`), committed lockfile, TypeScript **~6.0.3** (same typescript-eslint peer constraint as desktop `[REPO]`).
2. **Design-token sharing without coupling:** the extension keeps its own `src/styles/tokens.css` (the subset of `docs/design/MASTER.md` semantic variables it uses: surfaces, text, accent, status, focus ring, spacing 4/8/12/16, `--font-sans`/`--font-mono`), and CI runs `check-token-parity.mjs`, which parses both `apps/desktop/src/styles/tokens.css` and the extension's file and fails if any shared token name has a different value. No shared package, no npm workspace, no import across app roots. (Desktop token file found at `apps/desktop/src/styles/tokens.css` `[REPO]`.) Formatting helpers (bytes/speed) are ~40 lines duplicated with a unit test in each app instead of a shared dependency.
3. **Strict extension CSP** (explicit in the manifest, both browsers): `content_security_policy.extension_pages = "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"` — **no** `unsafe-eval`, **no** `unsafe-inline` for scripts or `<style>` elements, **no** `data:`/`blob:` in `script-src`, **no** remote origins, **no** `wasm-unsafe-eval`. (`style-src-attr 'unsafe-inline'` mirrors the desktop decision for inline `transform`/width attributes; if the popup needs none it is dropped.) `connect-src 'none'`: the extension never calls `fetch`/WebSocket — its only I/O channel is `runtime.connectNative` and browser APIs. Chrome MV3 forbids remote code in `script-src` anyway `[DOC]`; the gate asserts our own stricter policy.
4. **Zero telemetry/CDN/fonts:** system font stack, inline SVG sprite, no analytics SDK; static gate greps built output for `http(s)://` literals outside a short allowlist (docs links).
5. **Deterministic artifacts:** `dist-chrome.zip` (`wxt zip -b chrome`), `dist-firefox.zip` (`wxt zip -b firefox --mv3`), plus `sources-firefox.zip` via `git archive` + `BUILD.md` (Node/npm versions, exact commands). CI builds twice and diffs hashes (`reproducibility` job). Size budgets: extension zip ≤ 250 KB, popup JS gzip ≤ 40 KB.
6. **Extension-side dev tooling:** `vitest` + `@webext-core/fake-browser` (MIT, 2.0.2; already a WXT dependency) for unit tests; `web-ext lint` (Firefox) and `wxt build` warnings as CI gates; Playwright for Chromium E2E (ADR-016).

---

## 5. ADR-012 — NATIVE MESSAGING REGISTRATION: 4 BROWSERS × 3 OSes, PORTABLE ISOLATION

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated) · Host name (single, all browsers): **`dev.easydownload.native_host`** (valid under both regexes; parallels the Tauri identifier `dev.easydownload.desktop` `[REPO]`).

### 5.1 Verified per-user (no-admin) registration matrix

Legend of evidence: `D` official doc, `S` browser source, `T` third-party installer corroboration, `?` unverified.

| Browser | OS | **Where we write (per-user)** | Manifest key | Evidence |
| :-- | :-- | :-- | :-- | :-- |
| **Chrome** | Windows | `HKCU\Software\Google\Chrome\NativeMessagingHosts\dev.easydownload.native_host` (default value = full path to our manifest JSON) | `allowed_origins` | D (Chrome doc), S (`launch_context_win.cc`: `SOFTWARE\Google\Chrome\NativeMessagingHosts`; Chrome queries the 32-bit view first, then 64-bit `[DOC]`) |
| Chrome | macOS | `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/dev.easydownload.native_host.json` | `allowed_origins` | D |
| Chrome | Linux | `~/.config/google-chrome/NativeMessagingHosts/dev.easydownload.native_host.json` | `allowed_origins` | D |
| **Edge** | Windows | `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\dev.easydownload.native_host`. Search order: HKCU Edge → HKCU Chromium → HKCU Chrome → HKLM…; **only the first key found is read** | `allowed_origins` | D (Edge doc) |
| Edge | macOS | `~/Library/Application Support/Microsoft Edge/NativeMessagingHosts/…json` (non-Stable: `Microsoft Edge {Canary\|Dev\|Beta}`) | `allowed_origins` | D |
| Edge | Linux | `~/.config/microsoft-edge/NativeMessagingHosts/…json` | `allowed_origins` | D |
| **Brave** | Windows | **Chrome's key** `HKCU\Software\Google\Chrome\NativeMessagingHosts\…` (Brave has no Windows override; Chromium code reads only the Chrome key) | `allowed_origins` | S + T (KeePassXC: `TARGET_DIR_BRAVE = TARGET_DIR_CHROME` on Windows) |
| Brave | macOS | **Chrome's directory** per brave-core (`BraveMainDelegate::PreSandboxStartup` overrides `DIR_USER_NATIVE_MESSAGING` to `…/Google/Chrome/NativeMessagingHosts` on macOS) **and** `~/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts/` per KeePassXC | `allowed_origins` | S vs T **conflict → ?** |
| Brave | Linux | `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/…json` (KeePassXC); brave-core overrides to `chrome::GetDefaultUserDataDirectory()` which in a Brave build is Brave's own dir | `allowed_origins` | T + S (comment in source says "Chrome locations"; code resolves Brave's dir) → **? verify** |
| **Chromium** | Windows | `HKCU\Software\Chromium\NativeMessagingHosts\…` (Chromium-branded builds read this **first**, then Chrome's key) | `allowed_origins` | S |
| Chromium | macOS | `~/Library/Application Support/Chromium/NativeMessagingHosts/…json` | `allowed_origins` | D |
| Chromium | Linux | `~/.config/chromium/NativeMessagingHosts/…json` | `allowed_origins` | D |
| **Firefox** | Windows | `HKCU\SOFTWARE\Mozilla\NativeMessagingHosts\dev.easydownload.native_host` | **`allowed_extensions`** | D (MDN) |
| Firefox | macOS | `~/Library/Application Support/Mozilla/NativeMessagingHosts/…json` | `allowed_extensions` | D |
| Firefox | Linux | `~/.mozilla/native-messaging-hosts/…json` (system-wide alternatives `/usr/lib/mozilla/…`, `/usr/lib64/mozilla/…` — **not used**, need admin) | `allowed_extensions` | D |

System-wide locations (HKLM, `/etc/opt/chrome/…`, `/Library/…`) exist for all browsers `[DOC]` and are **never used** (zero-admin invariant).

**Schema difference (verified):** Chromium manifests use `allowed_origins: ["chrome-extension://<id>/"]` (no wildcards `[DOC]`); Firefox uses `allowed_extensions: ["<gecko-id>"]` `[DOC]`. Chrome ignoring/rejecting the Firefox key and vice-versa is the documented contract; the registrar therefore renders **two different JSON documents** (never one hybrid file), named `dev.easydownload.native_host.chromium.json` / `.firefox.json` on Windows (where the file location is free) and `dev.easydownload.native_host.json` in each browser's directory on macOS/Linux (where the file name must equal the host name `[DOC mdn-nm: "name of the app manifest is <name>.json"]`).

**Edge+Chrome ID consequence:** because Edge reads only the first key it finds and falls back to Chrome's key, an Edge user with *only* the Chrome registration would use the Chrome manifest, whose `allowed_origins` must then contain the **Edge** extension ID too `[DOC edge: "must add the extension IDs … both stores"]`. The Chromium manifest therefore lists **all Chromium-family store IDs** (CWS, Edge Add-ons, dev key).

### 5.2 Linux Snap / Flatpak and other sandbox caveats (honest)

- A sandboxed browser cannot see `~/.config/...` manifests nor launch a host outside its sandbox. Mozilla's design doc: a strictly confined Firefox *"cannot locate the native manifest … nor launch the native messaging host"* and must use the **WebExtensions XDG portal** (work in progress) or a native-messaging proxy `[DOC firefox-source-docs native-messaging-portal-design]`. The upstream `xdg-desktop-portal` PR is **not merged**; only Ubuntu ships a portal with the needed pieces; Firefox's `xdg-native-messaging-proxy` path is tracked in Mozilla bug 1955255 (open at search time) `[DOC bugzilla + snapcraft forum]`.
- Chromium snaps/Flatpaks: reports of no native messaging out of the box; community workarounds use `flatpak-spawn --host` wrapper scripts and *"the host manifests and the programs they point to must not be writable by the sandboxed browser, or the sandbox can be escaped"* `[3P kde forum + snapcraft forum, 2021–2025]`. I could not confirm current (Dec 2026) status `[UNV]`.
- **Decision:** Snap/Flatpak/Safari/mobile browsers are **unsupported in Phase 3**. `ezdl native-host status` detects likely sandboxed installs (presence of `~/snap/<browser>`, `~/.var/app/<flatpak-id>`) and prints an explicit "unsupported sandbox — use the .deb/.rpm/tarball build of the browser" message instead of silently writing a manifest that cannot work. We do **not** ship `flatpak-spawn` wrappers (they would reintroduce a shell-script host and a sandbox-escape surface).

### 5.3 `ezdl native-host install | uninstall | status` (the *only* writer)

**Invariants (testable, CI-asserted):** (1) nothing is written at app install time, at first run, or by the extension; (2) every write is a single explicit user command or a clearly-labelled Desktop Settings button; (3) before writing, the command prints the **exact list** of files/registry values it will create (a `plan`), and requires `--yes` (CLI) or a confirm dialog (Desktop); `--dry-run` prints the plan only; (4) `uninstall` removes **only entries carrying our marker**; (5) never HKLM, never admin, never outside the plan.

| Command | Behaviour |
| :-- | :-- |
| `ezdl native-host status [--json]` | For each supported browser × OS target: `absent` / `installed(host path OK)` / `stale(host path missing or version mismatch)` / `foreign(host name present but not ours)` / `unsupported-sandbox`. Shows which registration is active (**Standard** vs **Portable root X**). Read-only. |
| `ezdl native-host install [--browser chrome,edge,firefox,brave,chromium\|all] [--portable <dir>] [--manifest-dir <dir>] [--extension-id <id>… (dev builds only)] [--yes\|--dry-run]` | (a) resolve target mode via `dm_platform::resolve_app_dirs`; (b) copy host to its stable location (Q9); (c) render manifests; (d) write manifests + registry values; (e) write `ezdl-native-host.json` (daemon path) beside the host copy; (f) re-run `status`. |
| `ezdl native-host uninstall [--browser …] [--yes]` | Removes manifests/registry values **whose JSON `description` equals our fixed marker string and whose `path` points at a host we manage**; deletes the host copy and side config only if no other registration references it. |

**Marker:** manifest `"description": "EASY DOWNLOAD native messaging host (managed by ezdl; remove with: ezdl native-host uninstall)"`. A different description ⇒ `foreign` ⇒ refused without `--force-replace`.

**Single host name ⇒ one active registration per browser.** Standard and Portable installs *compete* for the same registry value / file name. The designed behaviour for "switching": `install` detects an existing registration pointing at a *different* root and prints "This will replace the active registration (currently: Standard → will become: Portable E:\ezdl). Continue?"; `uninstall` restores nothing (no hidden backups of other apps' entries). The extension shows "Host not found" with a link to the status command when the active target is unreachable (e.g. USB drive removed) and fails open (ADR-013). Alternatives (two host names tried in sequence) were rejected: the extension would have to probe names it cannot enumerate and `connectNative` to a missing host only fails asynchronously.

**Portable mode (CRITICAL invariant, concrete design):**
- Running `ezdl` / the desktop app / the daemon in portable mode **writes nothing** to `HKCU`, `~/.config`, or `~/Library` — registration exists *only* if the user runs `ezdl native-host install --portable <root>` (or presses the labelled Settings button).
- **Windows:** the manifest JSON files live **inside the portable root** (`<root>\data\native-host\…json`); the **only** outside write is the registry default value pointing at them — disclosed in the plan. (KeePassXC does the same: with a portable config the JSON is saved "to the application folder" `[3P NativeMessageInstaller.cpp]`.)
- **macOS/Linux:** the browser-mandated directory is outside the root by necessity; the plan lists the exact file; no other file outside the root is written.
- The host binary used by a portable registration is `<root>\ezdl-native-host(.exe)` sitting beside the existing `.portable` marker (the portable archives from `release.yml` already place `ezdl`, `ezdl-daemon`, `ezdl-desktop` and `.portable` in one directory `[REPO release.yml:264-271]`; M3.4 adds the host there). The host then resolves portable mode **from its own exe directory**, with no arguments.
- **Standard-mode** registration points to the stable copy (Q9) so AppImage mount points, `.app` translocation, and updater replacement cannot break it.

**Desktop integration (M3.4):** Settings → "Browser integration" panel calls the same library through new explicit-ACL Tauri commands (`native_host_status`, `native_host_install_plan`, `native_host_install`, `native_host_uninstall`); the WebView never receives a path other than display strings returned by the plan; the confirm dialog is opened from Rust. The Phase 2 capability allow-list script is extended (it already asserts handler/`build.rs` parity `[REPO]`).

### 5.4 Windows registry FFI

Needs `RegCreateKeyExW` / `RegSetValueExW` / `RegDeleteKeyW` / `RegGetValueW`. **Recommended:** a small safe wrapper module in `dm-platform` (`windows.rs` already hosts the project's Win32 FFI with `// SAFETY:` comments `[REPO]`) + the extra `windows-sys` feature `Win32_System_Registry`. Alternative (rejected): `winreg` crate (new dependency + a second FFI surface outside the isolation boundary). Tests: HKCU write → read-back → delete under a unique test key name (`dev.easydownload.native_host.test.<uuid>`), restoring state; skipped on non-Windows.

### 5.5 Verification & what is still unknown

- **Empirical (M3.4, this machine has Chrome 159.0.8154.110, Edge 159.0.4402.55, Brave 159.1.101.67; no Firefox):** register in a **throw-away profile directory** (Chromium reads `<user-data-dir>\NativeMessagingHosts` — verified in `chrome_paths.cc: DIR_USER_NATIVE_MESSAGING = DIR_USER_DATA + "NativeMessagingHosts"` `[SRC]` — on Linux/macOS; on Windows only the registry is consulted `[SRC]`) and prove a real `connectNative` round-trip per browser; resolve the Brave macOS/Linux contradiction from the Linux CI runner (Brave is not preinstalled `[UNV]`; M3.4 either installs Brave's `.deb` in CI or leaves Brave macOS/Linux as "manual matrix").
- **Coexistence note:** this machine already has another download manager's native host registered (`com.tonec.idm`, HKCU Chrome+Edge+Mozilla keys) `[EMP]`. Two interceptors can both react to the same `downloads.onCreated`; ADR-013 re-checks the item is still `in_progress` immediately before enqueueing, and the popup shows a "another download manager detected" hint only if `management` permission were granted — **it is not requested**, so no detection; documented limitation.


---

## 6. ADR-013 — MV3 SERVICE-WORKER LIFECYCLE, SAFE INTERCEPTION, `POST`/ONE-TIME-URL PROTECTION, FAIL-OPEN

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated)

### 6.1 Verified lifecycle facts

| Fact | Evidence |
| :-- | :-- |
| Chrome terminates an extension service worker after **30 s of inactivity**, when a single event/API call exceeds **5 min**, or when a `fetch()` response takes > 30 s; receiving an event or calling an extension API resets the idle timer. Global variables are lost; persist to `storage`. | `[DOC sw-lifecycle]` |
| **Chrome 105+:** an open `runtime.connectNative()` port **keeps the service worker alive**; if the host crashes/exits the port closes and the worker may terminate — *"guard against this by calling `connectNative()` in the port's `onDisconnect` handler"*. | `[DOC sw-lifecycle]` |
| Alarms: minimum period **30 s** (Chrome 120+). | `[DOC sw-lifecycle]` |
| Firefox MV3 uses **non-persistent event pages** (`background.scripts`); a page does not unload while visible views/message ports are open; background `setTimeout` timers do not survive idling — use `alarms`. Whether an open **native** port keeps a Firefox event page alive is **not stated** in MDN. | `[DOC mdn-background-scripts]`; native-port behaviour `[UNV]` |
| `chrome.downloads.DownloadItem` exposes `url`, `finalUrl` (Chrome 54+), `referrer`, `incognito`, `mime`, `totalBytes`, `fileSize` (−1 if unknown), `byExtensionId`, `canResume`, `state`; **there is no HTTP-method field**. `DownloadOptions.method` applies only to *starting* a download. | `[DOC downloads]` |
| **Firefox** `DownloadItem` has `url`, `referrer`, `incognito`, `byExtensionId`, **`cookieStoreId`**, … and **no `finalUrl`**. Chrome's `finalUrl` can be an **empty string** before redirects resolve (reported by the Architect; docs do not promise non-empty) — the design is robust to both. | `[DOC mdn downloads.DownloadItem]` (Firefox fields), `[UNV: Chrome empty-string case — defended by construction]` |
| `storage.session` is held in memory for the browser session, limited to **10 MB**, cleared when the browser stops or the extension is disabled/uninstalled, and not exposed to content scripts by default. | `[DOC mdn storage.session]` (Firefox ≥ 140 is our floor) |
| `activeTab` is granted by **executing an action, a context-menu item, or a keyboard command** (Chrome) / `menus.onClicked`, toolbar button, `commands.onCommand` (Firefox). | `[DOC chrome activeTab]`, `[DOC mdn activeTab permission]` |
| `webRequest` and `cookies` are valid `optional_permissions` in Firefox; Chrome's non-optional list is only `debugger, declarativeNetRequest, devtools, geolocation, mdns, proxy, tts, ttsEngine`; `permissions.request()` must run inside a user gesture. | `[DOC mdn optional_permissions]`, `[DOC chrome optional permissions]` |
| `webRequest` stays available in MV3 for **observation** (non-blocking); only `webRequestBlocking` is restricted (policy-installed extensions excepted). It needs the `webRequest` permission **plus host permissions** for the URLs observed. | `[DOC webRequest]` |
| `webRequest` details carry `method`, `tabId`, `requestId`, `url`; `requestBody` is only delivered when `"requestBody"` is requested in `extraInfoSpec`. | `[DOC webRequest]` |

### 6.2 Design rules (lifecycle)

1. **No persistent state in the worker.** Settings in `storage.local`; the method/tab cache and one-shot flags in `storage.session` (in-memory, cleared on browser exit) `[DOC mdn storage.session]`. Every top-level listener is registered synchronously on worker start (MV3 requirement).
2. **On-demand native port.** `connectNative` only when there is work (enqueue, confirm, refresh, popup open). The port is closed after **20 s idle** so the worker can sleep; a 60 s `alarms` tick (configurable 30–300 s) does `connect → status → badge → disconnect`. **No always-open port** (it would pin the worker, i.e. permanent idle RAM, on Chrome). The cost is one extra host process launch per tick, bounded by the host's ~1 MB image.
3. **Reconnect discipline:** `onDisconnect` ⇒ read `runtime.lastError` once; exponential backoff 1, 2, 4, … ≤ 30 s with jitter; at most 3 attempts per user action; **no retry loops while the popup is closed** except the alarm tick. This avoids "polling storms" when the host is unregistered (error: host not found) — after 3 failures the badge shows `!` and nothing else runs until the next alarm/popup/user action.
4. **Firefox:** same code path; the event page may unload earlier than Chrome's worker; since nothing is held in memory that is not also in `storage`, either behaviour is correct. `[UNV]` whether a native port pins the event page → spike in M3.2 (measure with a real Firefox on the CI Linux runner).

### 6.3 What may be intercepted — classification (pure function, unit-tested)

Input: `DownloadItem` + method/tab cache + settings. **Intercept only if ALL are true:**

| # | Rule | Default |
| :-- | :-- | :-- |
| 1 | `state == "in_progress"` **re-read via `downloads.search({id})` immediately before acting** (covers another download manager having already cancelled it — see ADR-012 coexistence) | required |
| 2 | `incognito == false` (belt-and-braces: manifest is `not_allowed`, Q2) | required |
| 3 | `byExtensionId` is unset (never intercept downloads started by an extension, incl. ours) | required |
| 4 | Let `effectiveUrl(item) = (item.finalUrl && item.finalUrl.length > 0) ? item.finalUrl : item.url` (**never** `finalUrl ?? url`: `"" ?? url` is `""`; Firefox has no `finalUrl`). The scheme of `effectiveUrl` ∈ {`http`,`https`}. **Never** `blob:`, `data:`, `file:`, `filesystem:`, `chrome:`, `chrome-extension:`, `moz-extension:`, `about:`, `ftp:`, `javascript:` | required |
| 5 | Size gate: if `totalBytes ≥ 0` then `totalBytes ≥ threshold` (default **1 MiB**, configurable 0–10 GiB); if size unknown (`−1`) then require extension ∈ *include list* **or** `mime` ∈ *include list* (archives/disk images/installers/video/audio/large documents presets) | threshold 1 MiB |
| 6 | Host not in user **bypass list** (exact host, optional "include subdomains"); extension not in user *exclude list*; global switch **on**; no active **one-shot bypass** (armed ≤ 10 s from popup button or `commands` shortcut) | on |
| 7 | **Positive GET evidence:** the method cache holds an entry for this download's URL chain whose every hop is `GET` (see 6.4). **No entry ⇒ NOT intercepted.** | required |
| 8 | Host permission + `webRequest` granted (Q3 opt-in); otherwise the extension is in **manual mode** and `onCreated` interception is simply not registered | opt-in |
| 9 | Concurrency: ≤ 4 hand-offs in flight; beyond that the download stays with the browser | 4 |

Because rule 7 requires *positive* evidence, **every unknown resolves to "leave it to the browser"**.

### 6.4 The `POST` / one-time-URL trap — verified mechanism and design

- *Problem (verified):* the browser has already issued the request and is streaming the response when `downloads.onCreated` fires. If we cancel and the daemon re-issues the URL as `GET`, a `POST`-generated export (bank statements, report builders) or a single-use token URL either fails or yields a different/empty document.
- **Mechanism — method cache.** A non-blocking `webRequest.onBeforeRequest` listener (`urls: ["<all_urls>"]`, `types: ["main_frame","sub_frame","other"]`; **the exact request `type` of each download trigger is `[UNV]` and is the first M3.3 spike**) writes `{url, method, tabId, requestId, ts}` to `storage.session` (TTL **120 s**, LRU cap **256** entries, ≈ 40 KB). `onBeforeRedirect` links `requestId` chains so that **method taint propagates through redirects** (any non-GET hop ⇒ the whole chain is "unsafe"). `effectiveUrl(item)` is used for lookup (an empty `finalUrl` falls back to `url`). The cache stores **no headers, no bodies**.
- **Why not heuristics alone:** file extensions/URL shapes cannot distinguish a POST export from a GET download; heuristics are used only for the *include* decision (rule 5), never as evidence of safety.
- **Cost (honest):** `webRequest` listeners wake the worker for each navigation-class request. Mitigations: type filter above (no images/scripts/XHR), handler is a 3-field write, no network, no await chains. Expected overhead measured in M3.3 (target: < 2 ms per event p95; worker idle RSS unchanged when browsing stops for 30 s). `[UNV]`
- **Permission impact:** needs `webRequest` + host permissions → hence the opt-in (Q3). Without it the extension is fully functional in manual mode.
- **Spike matrix (M3.3, on Chrome 159 / Edge 159 / Brave 159 installed locally + Firefox in CI):** `<a href>` to an attachment; `<a download>`; `window.open`; `location.assign`; top-level form `POST` returning `Content-Disposition: attachment`; iframe-targeted POST; `302`/`303` after POST (Post-Redirect-Get); signed one-time URL (server that serves the token once); `chrome.downloads.download()` by another extension; `blob:` from `fetch().then(blob)`; Range/resume. For each: observed `type`, cache hit/miss, and final user-visible outcome. Pass = **zero** POST/one-time cases mishandled.

### 6.5 Commit-after-confirm protocol (replaces "cancel then re-issue") — with `abort_handoff`

```text
onCreated(item)
  ├─ classify(item)                      (pure, <5 ms; any "no" ⇒ stop, browser continues)
  ├─ if item.canResume: downloads.pause(id)         (saves bandwidth during the probe; see note)
  ├─ port.enqueue(source:"intercept", items=[{url:effectiveUrl(item), referrer, title, hints, consent}])  ── deadline 1.5 s
  │       host: queue-full precheck → sanitize → POST /v1/downloads → {id, state}; id joins the host's UNCOMMITTED set
  │       ├─ error before any id exists (host missing / daemon offline / queue_full / SSRF / invalid) ──► FAIL-OPEN (nothing to abort)
  │       └─ id returned with state Queued (committable:false) ──► ABORT + FAIL-OPEN immediately (no 5 s wait)
  ├─ poll port.confirm({id}) every 250 ms, up to 5 s
  │       committable (Running with downloaded_bytes>0 | Verifying | Finalizing | Completed) ──► port.confirm({id, commit:true})  ◄── COMMIT POINT
  │       state ∈ {Failed, Cancelled, AwaitingRefresh, auth-like error} or timeout          ──► ABORT + FAIL-OPEN
  ├─ COMMIT (after the host acknowledged commit:true): downloads.cancel(id); downloads.erase({id}); badge ✓; the daemon job continues
  └─ ABORT + FAIL-OPEN: port.abort_handoff({id}) (daemon job cancelled, partial deleted, history row removed) — **then** if paused → downloads.resume(id);
               badge `!`; reason (no URL, no secrets) appended to a `storage.session` log (≤ 50 entries) shown in the popup
```

- **Why `abort_handoff` (Architect patch P2):** without it every fail-open *after* `enqueue` leaves a live (or queued) daemon job while the browser also finishes the file ⇒ **duplicate downloads**. With it, the daemon holds a job only for a download the browser has given up.
- **Order matters:** abort first, resume after; a failed `abort_handoff` is logged and surfaced ("duplicate possible") but never blocks the resume.
- **Crash safety:** if the extension/worker/port dies between `enqueue` and the commit point, the host's session-end hook aborts all uncommitted ids; since `downloads.cancel` is only ever called *after* the commit acknowledgement, the browser copy is intact. If the extension dies *after* the commit acknowledgement but before `downloads.cancel`, both copies run (a harmless duplicate).
- **Saturated queues (P2):** an intercept hand-off that cannot start immediately is useless (the browser copy is already streaming). The host therefore refuses with `queue_full` instead of queueing silently, and a `Queued` result is non-committable. (Non-intercept sources — context menu, LinkGrabber — *may* queue; that is normal daemon behaviour.)
- *Note on `pause`:* only used when `canResume == true` `[DOC DownloadItem.canResume]`; whether `pause→resume` is reliable for all servers is a spike item. If any doubt remains the pause is omitted (duplicate bandwidth for ≤ 5 s is the safe cost).
- **The browser copy is never cancelled before the daemon has proven it is receiving bytes.** A one-time URL consumed by the browser's first request makes the daemon's request fail ⇒ fail-open ⇒ the user keeps the browser's download.
- Daemon-side: the host adds `tags:["browser:<kind>"]` (existing field `[REPO EnqueueRequest.tags]`); the only daemon changes are the additive Q11 hardening (G-P3-1/2) in M3.2.

### 6.6 Fail-open guarantee — exhaustive failure table (each row becomes a test)

| Failure | Detection | Outcome |
| :-- | :-- | :-- |
| Host not registered / path missing / wrong origin | `connectNative` → `onDisconnect` with `lastError` | browser download untouched; badge `!`; popup: "Native host not installed — run `ezdl native-host install`" |
| Host crashes / killed mid-handoff | `onDisconnect` before COMMIT | untouched (resume if paused) |
| Daemon offline (`daemon_offline`) | host `error` frame | untouched; popup shows **Start daemon** button (user gesture) |
| Daemon rejects URL (`ssrf_blocked`, `invalid_url`, private network) | `rejected[]` | untouched |
| Server refuses daemon (401/403/429, no ranges, different content) | `confirm` → `Failed`/auth | untouched; popup suggests "Trust host" (ADR-014) when auth-like |
| Handoff > 1.5 s (`enqueue`) or no `Running` within 5 s | timers | untouched |
| Native protocol version mismatch | `hello` | auto-capture **disabled**, banner "Update extension/app"; browser downloads untouched |
| Extension error / worker killed mid-flow | `onSuspend`/restart; no half-state persisted | download untouched (cancel is the *last* step) |
| Daemon queue saturated (`queue_full`) or job returned `Queued` | host error / `committable:false` | **immediate** fail-open (no 5 s stall); job aborted if one was created |
| `abort_handoff` fails (host died) | error/disconnect | the host's session-end hook aborts the job; the browser copy resumes; popup notes "duplicate possible" |
| `downloads.cancel` itself fails (after commit) | rejected promise | the item stays; daemon job continues ⇒ **duplicate download** (user-visible, harmless); logged |

### 6.7 Manifest permission set (Chromium; Firefox identical except noted)

- **Required:** `downloads`, `nativeMessaging`, `storage`, `contextMenus`, `activeTab`, `scripting`, `alarms`.
- **Optional (requested on user gesture; Q3 locked):** `optional_permissions: ["webRequest", "cookies"]` and **`optional_host_permissions: ["<all_urls>"]`**. Verified `[DOC]`: both browsers accept `webRequest` and `cookies` as optional API permissions; `permissions.request()` must be called inside a user-gesture handler; listeners that depend on a not-yet-granted permission are registered from `permissions.onAdded` and re-registered at every worker start when already granted.
- `commands`: `toggle-capture` (default unbound), `bypass-next` (default unbound; users bind in `chrome://extensions/shortcuts` — we avoid claiming defaults that may collide).
- **Absent by design:** `tabs`, `history`, `bookmarks`, `management`, `notifications`, `declarativeNetRequest*`, `webNavigation`, `<all_urls>` content scripts, `externally_connectable`, `web_accessible_resources`, `host_permissions` (required).
- `incognito: "not_allowed"`; `minimum_chrome_version: "120"`; Firefox `strict_min_version: "140.0"` (`gecko_android.strict_min_version: "142.0"`).
- Install-time warnings: with host access optional, the Chrome install prompt should list only the API-permission warnings (downloads, native app communication); exact strings `[UNV]`, captured in M3.5 for the store listing.
- **Dev key (Q1 locked):** unpacked dev/CI builds inject a development public `"key"` (so the ID is deterministic and `allowed_origins` works); the private half is neither committed nor retained (only the public key is needed to load unpacked). **Store-release zips MUST NOT contain `"key"`** (CWS/Edge reject unauthorized keys on upload) — gate R-13. Firefox gecko ID `ezdl@easy-download.dev`; `minimum_chrome_version` is emitted **only** for Chromium (gate R-14).

---

## 7. ADR-014 — EXPLICIT-CONSENT EPHEMERAL COOKIE / HEADER HANDOFF, HOST-SIDE SANITIZATION, INCOGNITO

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated)

### 7.1 Verified facts that shape the model

- `[REPO]` The daemon keeps request headers **in memory only** ("zero SQLite persistence") and scrubs them on completion (`crates/dm-daemon/src/orchestrator.rs:848, 1791`); persisted `settings`/`downloads` rows hold no headers. `Redacted<T>` wraps every secret on the wire (`wire_secret_map`).
- `[REPO crates/dm-net/src/redirect.rs:61-79, 199-204]` — **cross-origin redirect hygiene is strict allowlist**: only `accept`, `accept-language`, `cache-control`, `pragma`, `user-agent` survive a scheme/host/port change; everything else (incl. `Cookie`, `Authorization`) is dropped (`CVE-2026-64684`). Same-origin hops keep all caller headers.
- `[REPO crates/dm-net/src/h1_h2.rs:251-262]` — caller headers are **appended** after the engine's own `User-Agent`; only `Host` and `Proxy-Authorization` are skipped. (A caller-supplied `Range`/`Accept-Encoding`/`Content-Length` would sit beside the engine's own → motivates host allowlist **and** the daemon backstop Q11.)
- `[REPO v1.rs RefreshRequest]` — `POST /v1/downloads/{id}/refresh` accepts `new_url`, `referrer_url`, `headers`; if `headers` is empty the previous in-memory headers are reused (`orchestrator.rs:2120-2125`). Identity verification (Content-Length + ETag / Block-0 BLAKE3) is in `dm-core`; the browser extension cannot weaken it.
- `[DOC webRequest]` capturing `Cookie`/`Authorization` from `onSendHeaders` requires `extraHeaders` + host permissions. `[DOC MDN permissions]` the `cookies` API works only for hosts covered by granted host permissions.
- `[DOC permission-warnings]` `activeTab` shows no warning; optional permissions are the recommended pattern.

### 7.2 Decision — what is sent, when, and how

**(1) No header capture, no global observation of secrets.** `Referer` = `DownloadItem.referrer` (provided by the API `[DOC]`); `User-Agent` = the extension context's `navigator.userAgent`; `Accept-Language` = `navigator.languages`; `Accept` = a fixed value. None is secret, none needs `webRequest`. The `webRequest` listener of ADR-013 stores **method/tab only**.

**(2) Cookies via the `cookies` API at consent time, scoped exactly.**
- Request path: `cookies.getAll({ url: <the exact download URL>, storeId })` → build the `Cookie:` header from the returned name/value pairs (the API applies domain/path/`Secure` matching for `url`; `HttpOnly` cookies are readable by extensions; `SameSite` is *not* evaluated — documented limitation: a few cookies a cross-site navigation would have withheld may be included; they are still only ever sent to the **same URL's host** the user already authenticated to). Partitioned (CHIPS) cookies are not requested `[UNV: API default when `partitionKey` omitted]`.
- `storeId` (P1): **Firefox — use `item.cookieStoreId` first** (the `DownloadItem` exposes it directly `[DOC mdn]`), then fall back to the originating tab's `cookieStoreId` (from the method cache's `tabId`); **Chrome** — resolved from the originating `tabId` via `cookies.getAllCookieStores()`. When the store cannot be determined ⇒ **no cookies are sent** (fail-open to an unauthenticated probe, which then fails open to the browser).
- **Never** written to `storage.local`/`sync`/`session`, never logged, never placed in any DOM; they live in one local variable from `getAll` to `postMessage` on the port, and the extension drops the reference immediately.

**(3) Consent gate (default-deny).**
| Mechanism | Scope | Persistence |
| :-- | :-- | :-- |
| **Trusted-host list** (Options page) | exact host (+ optional "include subdomains" tick) | stores **host strings only** in `storage.local` — no secrets |
| **Per-action explicit** | one context-menu item "Download with EASY DOWNLOAD — including my login cookies for `<host>`", or the "Include login cookies" checkbox in LinkGrabber / Refresh dialogs | none (single use) |
| **Learn-on-failure** | when a handoff fails with an auth-like daemon error the popup offers "Trust `<host>`" (one click, adds to the list) — the file itself was already saved natively by the browser (fail-open) | list only |

The `cookies` permission is **optional**, requested the first time the user trusts a host or ticks the checkbox (user gesture). Until granted, no cookie code path can run.

**(4) `Authorization`: not in Phase 3 default flows** (Q6). Supported only for hosts the user explicitly lists under "Capture HTTP-auth for these hosts"; capture is a `webRequest.onSendHeaders` listener with `["requestHeaders","extraHeaders"]` **filtered to those hosts**, TTL 120 s in `storage.session`, and each use still requires a per-download confirmation. Off and invisible otherwise.

**(5) Host-side sanitization (`sanitize.rs`; pure, fuzzed).** The host rebuilds the header map from scratch:

| Rule | Detail |
| :-- | :-- |
| **Allowlist (case-insensitive)** | `Cookie` (only if `consent.cookies`), `Authorization` (only if `consent.authorization`), `User-Agent`, `Accept`, `Accept-Language`. `Referer` is **not** a header here: it is validated as a URL and sent in the typed `referrer_url` field. |
| **Dropped, counted, never forwarded** | everything else incl. `Host`, `Range`, `If-Range`, `Accept-Encoding`, `Content-Length`, `Content-Type`, `Transfer-Encoding`, `Connection`, `Upgrade`, `TE`, `Expect`, `Proxy-*`, `Origin`, `Sec-*`, `X-*` |
| **Value rules** | reject (whole item, `header_rejected`) if a value contains `\r`, `\n`, `\0`, or any byte < 0x20 except `\t`, or > 0x7E (non-ASCII) |
| **Limits** | ≤ 5 headers/item; `Cookie` ≤ 8 KiB; total ≤ 16 KiB/item; names must be RFC 7230 tokens |
| **URLs** | `http`/`https` only; ≤ 8 KiB; no whitespace/control chars before parse (the `url` crate silently strips tabs/newlines — same pitfall as Phase 2 `validate_url` `[REPO apps/desktop/src-tauri/src/validate.rs]`); host non-empty; **the same function is proposed to move into `dm-protocol::validate` so desktop and host share one implementation** (M3.2 decision). Filename hints: ≤ 255 bytes, no path separators, passed to the daemon only as a *hint* (daemon `SafeDestPath` is authoritative). |
| **Forwarding** | host never forwards `dest_dir`, `proxy`, `allow_private_network`, `max_bps`, `max_conns`, `priority_mode`, `expected_checksum`, `start_paused` (§3.4) |
| **Logging** | the host never logs headers/URLs; error frames carry fixed strings |

Daemon backstop (Q11, additive): mirror the denylist + CR/LF/NUL + count/size limits in `POST /v1/downloads` and `/refresh` so every client benefits.

**(6) Redirects/credential scope:** the extension uses `effectiveUrl(item)` (§6.3 — `finalUrl` only when non-empty, else `url`) so cookies are looked up for the host that actually served the file; `dm-net` additionally strips `Cookie`/`Authorization` on any cross-origin hop `[REPO]`. Referrer is passed as a typed field and applied per hop; **Q11 (approved) makes G-P3-2 mandatory in M3.2:** audit the per-hop `Referer` behaviour and trim it to the origin on cross-origin hops (test: redirect across origins ⇒ second hop's `Referer` has no path/query).

### 7.3 Incognito / private browsing

`incognito: "not_allowed"` (Q2): private tabs/windows are *invisible* to the extension `[DOC MDN incognito]`; in Chrome the extension cannot be enabled in incognito at all. This is the only structural way to guarantee zero cross-contamination with the **permanent** daemon history. A future opt-in requires a daemon "private job" (no history row, deleted on completion) — out of scope. MDN's warning applies if this is ever relaxed: with `spanning`, avoid leaking private-window state into non-private storage `[DOC]`.

### 7.4 Permission-review impact (what to put in the store listings)

| Permission | Class | CWS review impact | AMO | Our justification |
| :-- | :-- | :-- | :-- | :-- |
| `downloads` | required | "sensitive execution permission" `[DOC review-process]` | normal | observe/cancel browser downloads handed to the local manager |
| `nativeMessaging` | required | shows a native-app warning `[UNV exact text]` | normal | the only channel to the local daemon |
| `storage`, `contextMenus`, `alarms` | required | none | none | settings, menus, badge refresh |
| `activeTab` + `scripting` | required | no warning (`activeTab`) `[DOC]` | normal | on-gesture link capture; **no persistent content scripts** |
| `webRequest` + `<all_urls>` (optional) | optional | **"broad host permissions" → longer review** `[DOC review-process]` | normal | method cache for `POST` safety |
| `cookies` (optional) | optional | needs host permissions; extra review `[DOC]` | normal | consented authenticated downloads |
| Firefox `data_collection_permissions` | — | — | **required for new submissions since 2025-11-03** `[DOC]` | Q10 |


---

## 8. ADR-015 — ZERO-INVASIVE-INJECTION LINKGRABBER, CONTEXT MENUS, 1-CLICK SMART REFRESH, POPUP UI

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated)

### 8.1 No persistent content scripts (structural, gate-enforced)

- `manifest.json` has **no `content_scripts`**, no `web_accessible_resources`, no `externally_connectable`, no required host permissions. Page-side code runs only through `scripting.executeScript` **after a user gesture** (context-menu click / toolbar click / command) using `activeTab`. `[DOC]` (upgraded from `[UNV]`): selecting a context-menu item grants `activeTab` on **Chrome** ("Executing a context menu item") and **Firefox** (`menus.onClicked`; MDN support table), and `activeTab` shows no install warning `[DOC permission-warnings]`.
- The injected function is a **bundled static function** (no strings, no `eval`, no remote code) executed in the extension's **isolated world**: it reads `document.querySelectorAll('a[href],area[href]')` (+ optional `<source>/<video>/<audio>/<img>` presets) and **returns** a JSON array via the `executeScript` result. No DOM is modified, no globals added, no listener left behind, and nothing is posted to the page — a hostile page cannot observe, fingerprint, or message the extension. Result caps: ≤ 5,000 links, URL ≤ 8 KiB, text ≤ 256 chars.
- All captured data is **untrusted page content**: URL-parsed and scheme-filtered in the extension, again in the host and again in the daemon; displayed only through Svelte text bindings (`{@html}`, `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, `eval`, `new Function` are banned by the security gate).
- Idle cost: no content script anywhere ⇒ **zero per-page memory** in the browser from this extension (the only always-on cost is the worker + the `webRequest` listener if the user opted into auto-capture).

### 8.2 Context menus

| Menu item | Contexts | Action |
| :-- | :-- | :-- |
| "Download with EASY DOWNLOAD" | `link` (and `video`/`audio`/`image` `srcUrl` as a second item) | `info.linkUrl` → `enqueue{source:"context_menu"}`; trusted-host cookies if applicable; **no `activeTab` injection needed** |
| "Download with EASY DOWNLOAD — including my login cookies for `<host>`" | `link` | as above with per-action cookie consent (needs optional `cookies`) |
| "Capture all links on this page…" | `page` | `executeScript` collector → opens `linkgrabber.html` |
| "Capture selected links…" | `selection` | collector limited to the selection range |
| "Refresh expired download…" | `action` (toolbar) / popup | arms Smart Refresh (8.4) |

`contextMenus.create` runs in `runtime.onInstalled` (menus persist across worker restarts `[DOC]`); labels are static English in Phase 3 (i18n deferred).

### 8.3 Visual LinkGrabber v1 (Q4 scope)

Extension page `linkgrabber.html` (full tab, same CSP; payload handed over via a one-time key in `storage.session`, **never** via URL query/hash):
- Presets: *All, Archives, Programs/installers, Documents, Media (audio/video), Images*; include/exclude **extension lists**; **regex filter** (case-insensitive; evaluated in time-sliced chunks of ≤ 200 items with a 12 ms budget per slice and a hard 1.5 s cap → no ReDoS freeze; pattern ≤ 256 chars); text search; **dedup** on normalized URL (scheme/host lowercase, default port stripped, fragment removed); **numeric sequence generator** `…file_[001-500].zip` (zero-padded, max 5,000 expansions, host and scheme fixed to the template's — no cross-host expansion).
- Table: checkbox, filename (from URL path; text-only), host, ext, guessed type; selection counters; keyboard navigation; > 500 rows use CSS `content-visibility: auto` + pagination of 200 (no extra virtualization dependency).
- **Send:** items chunked ≤ 200 per `enqueue` frame (≪ 2 MiB inbound cap) with progress, per-item accept/reject summary (`rejected[].code` shown), optional "Include login cookies for these hosts" checkbox (per-action consent), optional "Start paused". **Destination and routing stay daemon-side** (Smart Router/Phase 2 rules) — the page has no directory picker.
- **Desktop hand-off is deliberately *not* used** in Phase 3 (no custom URL scheme handler registered by the installer; that would be another registration writing outside the app). The extension page is the batch UI; the desktop app shows the resulting queue.

### 8.4 1-Click Smart Expired-Link Refresh (end to end)

1. Badge/popup obtain `attention` via `list_attention` (`GET /v1/downloads?state=AwaitingRefresh`, daemon already supports the filter `[REPO server.rs parse_download_state]`) and the `attention` event from the `SmartRefreshRequired` broadcast `[REPO v1.rs DownloadEvent]`. The popup shows filename, **host only**, age.
2. **Refresh** (per row): the extension stores `{id, filename, size?, expiresAt: now+5 min}` in `storage.session` ("refresh armed") and opens the item's `referrer` (full URL returned by `list_attention`; **the host already validates it as `http(s)`**) in a new tab — **after the extension re-validates it (P6): `new URL(referrer)`, `protocol ∈ {"http:","https:"}`, length `<= 8 KiB`; otherwise `tabs.create` is not called and an error is shown** (a daemon-held referrer can originate from any local client). Manual alternative: pick one of the 5 most recent browser downloads from `downloads.search` in the popup.
3. The next browser download (or the picked one) that passes classification **and** whose filename (case-insensitive, query-stripped) matches the armed filename or whose user pick is explicit is routed to **`refresh{id,new_url,referrer,headers?,consent}`** instead of `enqueue`, using the same **commit-after-confirm** rules (cancel the browser copy only after the daemon returns `verified_by ∈ {etag, block0_blake3}`).
4. **Identity safety is the daemon's job and is untouched:** `new_content_length == saved_content_length` mandatory; strong-ETag match or Block-0 BLAKE3 comparison; mismatch ⇒ `409 RefreshIdentityMismatch` and the `.edpart` is not touched `[REPO 04_CORE_ENGINE_DESIGN §4.3]`. The extension surfaces the 409 as "That file doesn't match the one that expired" and the browser copy continues (fail-open) — a wrong link can never replace a partial file.
5. Credentials: same consent rules as ADR-014 (trusted host / per-action checkbox "Include login cookies"); without headers the daemon reuses its in-memory ones (`orchestrator.rs:2120`).
6. If the daemon restarted since expiry its in-memory headers are gone (headers are never persisted) — the refresh dialog therefore always offers the cookie checkbox.

### 8.5 Popup (WXT + Svelte 5; `docs/design/MASTER.md` tokens; WCAG 2.2 AA)

Fixed 340 × ≤ 480 px, system font stack, `--bg-surface`/`--text-primary`/`--accent`/status tokens, 1 px hairlines, **no gradients/blur/CDN/remote fonts/animations beyond 120 ms opacity** (`prefers-reduced-motion` ⇒ none). Sections (top → bottom):
1. **Connection row:** state pill — `● Connected v<daemon>` / `◐ Daemon offline [Start]` / `○ Host not installed [How to fix]` / `⚠ Update required` (icon + text, never colour alone).
2. **Live strip:** `↓ <speed> · <n> active · <q> queued` (mono, tabular-nums), updated from `summary` events while the popup is open.
3. **Controls:** **Capture downloads** global switch; **This site** bypass switch (exact host); **Pause all / Resume all**; **Bypass next download** (arms 10 s).
4. **Attention card** (only if count > 0): `AwaitingRefresh <n>` with a button that expands the refresh list (8.4).
5. **Recent 5** handed-off items (name, state; from `list` on host side; names only).
6. Footer: *Capture links on this page…*, *Options*, *Open EASY DOWNLOAD* (hint text only; no deep link in Phase 3).
Keyboard: logical tab order, visible focus ring (`--focus-ring`), switches are `role="switch"`, status updates through one polite live region; contrast pairs reuse the verified token set (parity-checked against desktop in CI, ADR-011).

### 8.6 Badge semantics

`""` (idle/on), `OFF` (global off), `!` red (host/daemon problem), `<n>` amber (AwaitingRefresh count), `✓` green for 3 s after a commit. Colours from tokens; the badge text, not colour, is the primary signal.

---

## 9. ADR-016 — PHASE 3 THREAT MODEL, TESTING MATRIX, CI/RELEASE INTEGRATION

**Status:** LOCKED (Gate 1 approved 2026-12-20; Gate 2 patches incorporated) · extends `07_SECURITY_THREAT_MODEL.md` TB-2 ("Browser Extension / Native Messaging … all URLs, filenames, paths are re-validated in `ezdl-daemon`; cookies/headers require explicit user opt-in" `[REPO 07:61]`).

### 9.1 Trust boundaries

`Web page (hostile)` → **TB-A** → `Extension (privileged, ours)` → **TB-B (Native Messaging stdio, browser-mediated origin check)** → `ezdl-native-host (ours, same user)` → **TB-C (OS-ACL'd local IPC + bearer token)** → `ezdl-daemon` → TB-1 (internet).

### 9.2 Threat table (STRIDE-oriented; every row has a control **and** a test)

| # | Threat | Control | Test / gate |
| :-- | :-- | :-- | :-- |
| T1 | **Malicious page spoofs messages / DOM links to the extension** (`postMessage`, fake `<a download>` UI, clickjacking the LinkGrabber) | No content scripts, no `externally_connectable`, no `onMessageExternal`, no `web_accessible_resources`; every `runtime.onMessage` handler checks `sender.id === browser.runtime.id` and that `sender.url` is an extension page; collector returns data by value; page data only rendered as text | gate rules R-3/R-4/R-6 (below); Vitest: handler rejects foreign `sender`; Playwright: page `postMessage` flood has no effect |
| T2 | **Compromised renderer tries to reach Native Messaging** | Only extension contexts can call `connectNative`; page cannot reach the port; `allowed_origins` restricts hosts to our IDs | manifest gate (IDs match); manual negative: another unpacked extension with a different ID gets "Access to the specified native messaging host is forbidden" `[UNV exact text]` |
| T3 | **Rogue extension ID launches `ezdl-native-host`** | Browser enforces `allowed_origins`/`allowed_extensions`; host re-checks `argv` (§3.5) and exits `3` before reading stdin | Rust integration test: spawn host with wrong/missing argv ⇒ exit 3, no stdout bytes |
| T4 | **Header/cookie exfiltration** across origins, profiles, private windows | Default-deny consent; cookies read per exact URL+store at consent time, never persisted; host allowlist; `dm-net` strips on cross-origin redirect; daemon memory-only; `incognito: not_allowed`; no `Authorization` by default | host sanitizer property tests; extension unit tests (no cookie read without consent/permission); integration test: capture daemon-side request with a mock origin and assert `Cookie` present same-origin and **absent after a cross-origin 302**; grep gate: no `storage.*.set` call receives cookie-shaped data |
| T5 | **CR/LF injection, path traversal, SSRF** via browser-supplied URL/filename/header | Triple validation (extension → host → daemon `validate_request_url`, `SafeDestPath`, connect-time IP checks); host builds the request itself (no pass-through) | fuzz target `fuzz_native_frame` + proptest on `sanitize.rs`; end-to-end: URLs to `127.0.0.1`, `169.254.169.254`, `*.localhost`, CRLF-laden values ⇒ `rejected` and **fail-open** |
| T6 | **npm supply chain** (typosquat, install scripts, malicious transitive update, compromised maintainer) | exact pins, committed lockfile, `npm ci --ignore-scripts`, `npm audit --audit-level=high`, `supply-chain-risk-auditor` at M3.1 and before each release, reproducible builds with double-build hash compare, no `eval`/remote code (CSP) so a poisoned dep cannot load code at runtime | CI `extension-ci`, `reproducibility`, release gate |
| T7 | **DoS** (flood of `enqueue`, giant frames, slow-loris stdin) | frame caps, 10 s partial-frame deadline, 500 items/frame, token bucket 20/s, ≤ 8 in-flight, daemon `MAX_IPC_BODY_BYTES`, WS slot cap 32 `[REPO]` | unit/fuzz + soak test |
| T8 | **Forged `confirm`/`refresh` to hijack or corrupt another download** | UUID validation; daemon identity checks decide refresh; extension only sends ids it got from `list_attention`/its own `enqueue` | negative tests with foreign ids; daemon 409 path test |
| T9 | **Hostile LinkGrabber input** (5,000 giant links, ReDoS, Unicode tricks) | caps (§8.1/8.3), time-sliced regex, text-only rendering | Vitest perf/limit tests; Playwright with a 20k-link page |
| T10 | **Tampered registration** (manifest/registry edited, foreign host of same name) | marker + plan + refuse foreign; host path inside user-writable-only dir; `status` reports `stale/foreign` | registrar unit tests on temp dirs + Windows HKCU test key; CI Windows job |
| T11 | **Protocol skew** (old host/new extension) | `hello` version negotiation; auto-capture disabled on mismatch | version-matrix test |
| T12 | **Compromised store account ⇒ malicious extension update** | minimal permissions (optional host access), 2FA + two owners on store accounts (process item), host allowlists IDs not versions, signed reproducible releases | release checklist (documented) — residual risk accepted |
| T13 | **Second download manager (IDM) cancels/handles the same item** | re-check `in_progress` before acting (rule 1), commit-after-confirm, dedup warning from daemon (`dedup_warning` field `[REPO]`) surfaced in popup | spike with IDM present on the dev machine |
| T14 | **Stale host copy after app update** | `status` compares host `--version` frame (`hello.host_version`) with the app version; Settings panel offers "Refresh host copy" (re-copy within the already-consented path) | registrar test |

### 9.3 Test strategy by layer

| Layer | Tooling | What |
| :-- | :-- | :-- |
| Rust unit/property | `cargo test`, `proptest` | framing (all length boundaries 0, 1, cap−1, cap, cap+1, `u32::MAX`), sanitize, caller check, registrar plan rendering per browser×OS (golden JSON incl. **schema difference Chromium vs Firefox**) |
| Rust fuzz | `cargo-fuzz` (new `fuzz_native_frame`, `fuzz_native_sanitize`) joining the 6 existing targets; CI `fuzz-compile` builds them `[REPO ci.yml fuzz-compile]` | frame parser, request JSON, header map |
| Rust integration (hard gate) | real `ezdl-native-host` process + real `ezdl-daemon` (portable temp root) + mock HTTP origin | stdio frames → enqueue → file bytes equal; cross-origin redirect credential strip; `AwaitingRefresh` → `refresh` success + 409; daemon killed ⇒ `daemon_offline`; oversized/garbage frames; stdout purity |
| Extension unit | Vitest + `@webext-core/fake-browser` | classify() truth table, method-cache taint through redirects, commit-after-confirm state machine incl. every fail-open row (§6.6), consent gate, LinkGrabber filters/sequence/dedup, popup a11y (`@testing-library/svelte`) |
| Static security gate | `scripts/check-extension-security.mjs` + negative-fixture tests (mirrors `check-tauri-security.mjs` `[REPO]`) | rules below |
| Browser E2E | Playwright (Chromium, persistent context, `--load-extension`, native host registered **inside the test profile dir**, which Chromium reads `[SRC chrome_paths.cc]`); Firefox via `web-ext run`/geckodriver add-on install `[UNV: exact harness chosen in M3.4 spike]` | install→enqueue→cancel-browser-copy; POST-skip corpus; one-time URL; daemon offline fail-open; Refresh flow; popup |
| Manual matrix (checklist in repo) | Chrome/Edge/Brave on this machine; Firefox on CI/another host; macOS + Linux by CI/other hosts | per browser: register, round trip, uninstall, portable switch, no-console-flash |

**`check-extension-security.mjs` rules R-1..R-14 (every rule has negative fixtures that fail loudly with the rule id):** **R-1** `manifest_version == 3` for **every** built target (catches WXT's Firefox-MV2 default); **R-2** permission allow-list (exact set of §6.7; anything else fails; `<all_urls>` only under `optional_host_permissions`); **R-3** no `content_scripts`, `externally_connectable`, `web_accessible_resources`, required `host_permissions`; **R-4** CSP exactly the §4.4 string (no `unsafe-eval`, no `unsafe-inline` outside `style-src-attr`, no `data:`/`blob:` in script, no remote origins, no `wasm-unsafe-eval`); **R-5** `incognito == "not_allowed"`; **R-6** source greps: `eval(`, `new Function`, `innerHTML|outerHTML|insertAdjacentHTML|document.write`, `{@html`, `importScripts`, `onMessageExternal`, `fetch(`/`XMLHttpRequest`/`WebSocket` (the extension has no network I/O), remote `http(s)://` literals outside an allowlist; **R-7** every `runtime.onMessage`/`onConnect` handler references `sender.id`; **R-8** ID parity: the ID derived from the dev public key equals the dev constant in `crates/dm-native-host/src/ids.rs`, and production constants are well-formed (32 chars `a`–`p`) and appear in the registrar test fixtures; **R-9** `package.json` has no `scripts.install|postinstall|preinstall`, lockfile has no non-registry (`git+`, `file:`, `http:`) resolutions, and top-level deps are on an explicit allow-list (no `@types/chrome`, `webextension-polyfill`); **R-10** size budgets (zip ≤ 250 KB, popup JS ≤ 40 KB gzip); **R-11** Firefox `browser_specific_settings.gecko.id` + `data_collection_permissions` present; **R-12** no `storage.*` write of keys matching `/cookie|authorization|token|secret/i`; **R-13 (P7a)** **store-release zips MUST NOT contain a manifest `"key"`** (dev/unpacked builds only; the check runs on the *zips*, not just the unpacked output); **R-14 (P7b)** the **Firefox manifest MUST NOT contain `minimum_chrome_version`** (WXT leaks it today `[EMP]`; Firefox config sets only `strict_min_version: "140.0"` and `gecko_android.strict_min_version: "142.0"`).

**Desktop gate update (P7c, planned for M3.4, not now):** `apps/desktop/scripts/check-tauri-security.mjs` currently hard-codes `bundle.externalBin == ["binaries/ezdl-daemon"]` and `build.rs`/capability/handler parity `[REPO]`. M3.4 changes it to require `externalBin == ["binaries/ezdl-daemon", "binaries/ezdl-native-host"]`, adds the four `native_host_status|native_host_install_plan|native_host_install|native_host_uninstall` commands to `APP_COMMANDS`, `generate_handler!`, and the capability allow-list, and extends the negative-fixture tests (a third `externalBin`, a missing or extra `native_host_*` command, a command granted but not registered). `FORBIDDEN_MANIFEST_CRATES` keeps `dm-core`, `dm-db`, `dm-net`, `dm-storage`; `dm-native-host` becomes an *allowed* desktop dependency only because its own graph is gated (§9.4) to exclude them.

### 9.4 CI / release integration (proposed jobs; nothing is added now)

| Job | Where | Gate |
| :-- | :-- | :-- |
| `native-host-boundary` | root (`ci.yml`) | `cargo tree -p dm-native-host` has none of the forbidden crates; 6-target `-i ring/reqwest/openssl/openssl-sys/native-tls/rusqlite/tauri` = 0; `cargo deny` (root) green |
| root `Format & Clippy`, `MSRV`, `Test Matrix` | existing | automatically include the new crate (workspace) incl. integration test on all 6 targets |
| `fuzz-compile` | existing | builds the 2 new targets |
| `native-host-release-ids` | new, in `release.yml` + `ci.yml` (dist build) | build `ezdl-native-host` with `--profile dist` **without** `dev-extension-ids`; byte-search the binary for the dev extension ID ⇒ must be absent; run the binary with the dev origin ⇒ exit `3` |
| desktop gate | existing `frontend-ci` | `check-tauri-security.mjs` updated in M3.4 (see R-gates above) |
| `extension-ci` | new, ubuntu | Node 22, `npm ci --ignore-scripts`, `svelte-check`, `eslint`, `vitest run`, `wxt build -b chrome` + `wxt build -b firefox --mv3`, `check-extension-security`, `check-token-parity`, `web-ext lint` (Firefox build), size budgets, `npm audit --audit-level=high` |
| `extension-reproducibility` | new | build both zips twice from clean checkouts, diff SHA-256; fail on mismatch |
| `extension-e2e-chromium` | new, ubuntu (headed under Xvfb) | Playwright E2E; initially non-blocking for 2 weeks then required |
| `extension-e2e-firefox` | new | harness per M3.4 spike; non-blocking until proven stable |
| `release.yml` additions | existing workflow | build `ezdl-native-host` with the `dist` profile for the 6 targets; bundle as Tauri `externalBin` + into portable archives (+ `.portable` adjacency); upload `dist-chrome.zip`, `dist-firefox.zip`, `sources-firefox.zip`, `SHA256SUMS`; `actions/attest` provenance for the zips and the host; installer size gate unchanged (< 20 MB; AppImage cap 120 MB) |
| AMO | release docs | `sources-firefox.zip` via `git archive` + `BUILD.md` (exact Node/npm, `npm ci --ignore-scripts`, `npx wxt zip -b firefox --mv3`) |

---

## 10. VERIFIED DEPENDENCY EVALUATION TABLE

### 10.1 New Rust dependencies

| Item | Needed? | Detail |
| :-- | :-- | :-- |
| New third-party crates for `dm-native-host` | **None** | prototype tree (139 crates) uses only crates already in `Cargo.lock`: `dm-ipc`(client), `dm-protocol`, `dm-platform`, `serde 1.0.230`, `serde_json 1.0.157`, `tokio 1.54.2` (`rt`,`io-std`,`io-util`,`time`,`sync`,`macros`), `url` (via `dm-ipc`), `thiserror 2.0.21` |
| Feature flag change | **Yes (1)** | root `windows-sys 0.101.0`: add feature `Win32_System_Registry` for the registrar (M3.4). Feature on an existing crate; no new crate. |
| Banned-crate invariants | **Hold** | `[EMP A.4]` 0 matches for `ring, reqwest, openssl, openssl-sys, native-tls, rusqlite, tauri, wry, rustls, axum, hyper-rustls, aws-lc-rs` on all 6 Tier-1 targets for the prototype |
| New fuzz targets | `fuzz_native_frame`, `fuzz_native_sanitize` | `fuzz/` is an excluded workspace with its own lockfile `[REPO]` |

### 10.2 npm packages for `apps/extension` (exact pins; versions & licenses queried today)

| Package | Exact pin | License | `engines.node` | Install script | Role | Notes |
| :-- | :-- | :-- | :-- | :-- | :-- | :-- |
| `wxt` | **0.21.5** | MIT | `>=22` | none | build framework | provenance ✔; single effective maintainer (bus-factor) |
| `@wxt-dev/module-svelte` | **2.0.5** | MIT | — | none | Svelte 5 integration | 17.7k dl/wk |
| `svelte` | **5.61.1** (match desktop now; 5.62.0 is latest and audit-clean in the scratch tree) | MIT | `>=18` | none | UI | bump desktop+extension together |
| `vite` | **8.4.4** | MIT | `^20.19.0 \|\| >=22.12.0` | none | bundler | not in any `CVE-2026-140097` range `[REPO desktop audit]`; WXT peer `^8.0.0-0` ✔ |
| `@sveltejs/vite-plugin-svelte` | **7.3.3** (transitive of the module; pin as desktop) | MIT | `^20.19 \|\| ^22.12 \|\| >=24` | none | | |
| `typescript` | **~6.0.3** | Apache-2.0 | `>=16.20.0` | none | typecheck | TS 7.1.2 is latest but `typescript-eslint 8.76.0` peers `<6.1.0` `[REPO phase-2 audit F8]` |
| `vitest` | **5.1.2** | MIT | `^22.12.0 \|\| ^24 \|\| >=26` | none | unit tests | |
| `@testing-library/svelte` / `jsdom` | **5.4.2** / **29.1.1** | MIT / MIT | jsdom `^22.13` | none | component tests | same pins as desktop (jsdom 31.x needs Node ≥ 22.22.2) |
| `@webext-core/fake-browser` | **2.0.2** (transitive dep of WXT; pin if imported directly) | MIT | `*` | none | `browser.*` mocks | |
| `@wxt-dev/browser` | **0.3.10** (transitive) | MIT | — | none | `browser` types/namespace (replaces `webextension-polyfill`, MPL-2.0) | |
| `eslint` `10.17.0`, `eslint-plugin-svelte` `3.24.1`, `typescript-eslint` `8.76.0`, `@eslint/js` `10.0.1`, `globals` `17.15.0`, `svelte-check` `4.8.1` | as desktop | MIT/BSD/Apache | | none | lint/check | identical to the audited desktop set |
| `web-ext` | **10.10.0** (CI-only devDependency) | **MPL-2.0** | `>=20` | none (registry `scripts.install/postinstall/preinstall` empty `[EMP]`) | `web-ext lint` for Firefox | dev/CI tool, never bundled; large transitive tree (`addons-linter`, `fx-runner`, …) — audited on the real lockfile at M3.1; MPL acceptable for tooling |
| `@playwright/test` | **1.66.1** (CI-only) | Apache-2.0 | `>=20` | none (registry scripts empty `[EMP]`; browsers come from an explicit `npx playwright install chromium` CI step) | Chromium E2E | audit at M3.1 |
| **Not used:** `@types/chrome` (single human publisher `[EMP B]`, redundant with `@wxt-dev/browser` types), `webextension-polyfill` (MPL-2.0 in shipped code), Plasmo, CRXJS, any `@tauri-apps/*`, any analytics/CDN package | — | — | — | — | — | |

Scratch-tree facts `[EMP A.1/B]` (7 direct, 184 total packages): `npm audit` 0 vulnerabilities; licenses MIT 141 / BSD-2 13 / MPL-2.0 12 (`lightningcss*`, build-time) / ISC 9 / Apache-2.0 6 / BSD-3 3; only install script = optional `fsevents`; `supply-chain-risk-auditor`: 0 advisories on 7 direct + 175 verified transitive packages. The real extension lockfile is re-audited at M3.1.

---
