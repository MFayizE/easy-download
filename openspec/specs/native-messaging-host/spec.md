# native-messaging-host Specification

## Purpose

Define `crates/dm-native-host` (library) and `downdeck-native-host` (binary): a tiny, boundary-clean Native Messaging host that translates a closed, versioned JSON protocol from the browser extension into authenticated `/v1/...` calls on `downdeck-daemon`, never exposing secrets, paths, or arbitrary daemon routes to the browser.

## Requirements

### Requirement: Dedicated Boundary-Clean Host Crate
`dm-native-host` SHALL be the 10th root-workspace crate, depending only on `dm-ipc` (`client`), `dm-protocol`, `dm-platform`, `serde`, `serde_json`, `tokio`, `url`, and `thiserror`. Its dependency graph MUST contain none of `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `rusqlite`, `rustls`, `axum`, `tauri`, `clap`, `dm-core`, `dm-db`, `dm-net`, or `dm-storage` on any Tier-1 target.

#### Scenario: Forbidden crates are absent on every Tier-1 target
- **WHEN** CI runs `cargo tree -p dm-native-host --target <t> -e normal,build -i <crate>` for each forbidden crate and each of the six Tier-1 targets
- **THEN** every command MUST report zero matches and `cargo deny check` MUST exit `0`

#### Scenario: No unsafe or panicking code
- **WHEN** the crate is linted with the workspace lints plus `clippy::print_stdout = "deny"`
- **THEN** `cargo clippy --workspace --all-targets -- -D warnings` MUST pass and non-test code MUST contain no `unsafe`, `unwrap`, `expect`, or `panic!`

### Requirement: Strict Length-Prefixed Framing With Hard Limits
Frames SHALL be a 4-byte little-endian `u32` length followed by UTF-8 JSON. Inbound frames MUST NOT exceed `2 MiB` and the length MUST be checked before any allocation; outbound frames MUST NOT exceed `512 KiB` (lists paginate). Zero-length frames, oversize prefixes, invalid UTF-8, and a stalled partial frame (`10 s`) MUST be rejected and terminate the session.

#### Scenario: Hostile length prefix never allocates
- **WHEN** the host reads a prefix of `0xFFFFFFFF` or `2 MiB + 1`
- **THEN** it MUST write one `frame_too_large` error frame, allocate no payload buffer, and exit non-zero

#### Scenario: Boundary lengths behave exactly
- **WHEN** frames of length `0`, `1`, `2 MiB - 1`, and `2 MiB` are submitted
- **THEN** `0` MUST be rejected as `empty_frame`, and the others MUST be parsed (valid JSON) or rejected as `invalid_request` without panicking

#### Scenario: Stdout carries only frames
- **WHEN** the real binary processes valid, invalid, and oversized input
- **THEN** every byte written to stdout MUST belong to well-formed frames and nothing else

### Requirement: Closed Typed Protocol v1 With Duplicate-Key Rejection
Every message SHALL carry `"v": 1` and use `#[serde(deny_unknown_fields)]` types. Frame decoding MUST first reject duplicate JSON object keys at any depth (including inside `headers`) by an explicit check in `frame.rs`, and MUST NOT deserialize requests into `serde_json::Value`, untagged enums, or flattened structs.

#### Scenario: Duplicate operation key is rejected
- **WHEN** the frame `{"v":1,"op":"status","op":"start_daemon"}` is submitted
- **THEN** the host MUST reject it as `invalid_request` and MUST NOT execute either operation

#### Scenario: Duplicate keys in maps and escaped keys are rejected
- **WHEN** a frame contains `{"headers":{"Cookie":"a","Cookie":"b"}}` or the keys `"op"` and `"\u006fp"` in one object
- **THEN** the host MUST reject the frame as `invalid_request`

#### Scenario: Unknown version and unknown fields are rejected
- **WHEN** a request has `"v": 2`, or an unknown field, or an unknown `op`
- **THEN** the host MUST respond `unsupported_version` (listing `[1]`) or `invalid_request` and MUST NOT call the daemon

### Requirement: Caller Verification Before Any I/O
Before reading stdin the host SHALL verify its caller: on Chromium exactly one `argv` entry equal to `chrome-extension://<id>/` with `<id>` in the compiled-in allowlist (tolerating `--parent-window=<digits>` in any position, rejecting missing, unknown, duplicate, or extra arguments); on Firefox `argv[1]` an existing `.json` path and `argv[2]` the compiled-in gecko ID. Any failure MUST exit `3` with no stdout bytes.

#### Scenario: Wrong or missing origin is refused
- **WHEN** the host is started with no argument, an unknown extension ID, two different origins, or an unrecognized flag
- **THEN** it MUST exit `3` without reading stdin or writing stdout

#### Scenario: Windows parent-window flag is tolerated
- **WHEN** Chromium on Windows passes `chrome-extension://<allowed-id>/` and `--parent-window=0` in either order
- **THEN** the host MUST accept the caller

#### Scenario: Dev extension IDs never ship in release binaries
- **WHEN** the host is built with the production `dist` profile and without feature `dev-extension-ids`
- **THEN** the dev extension ID string MUST NOT be present in the binary and a dev-origin argument MUST be refused

### Requirement: Daemon Adoption Without Implicit Spawning
The host SHALL resolve its mode with `dm_platform::resolve_app_dirs(None, current_exe)` so a host beside `.portable` is portable without arguments, adopt a running daemon via `GET /v1/health`, and MUST NOT spawn the daemon on `hello` or `status`. Only an explicit `start_daemon` request (user gesture) MAY spawn it, using the path from `downdeck-native-host.json`.

#### Scenario: Offline daemon is reported, not started
- **WHEN** `hello` arrives while no daemon runs
- **THEN** the response MUST report `daemon.state = "offline"` and no daemon process MUST be started

#### Scenario: Side-config trust boundary
- **WHEN** `downdeck-native-host.json` is group/world-writable, not owned by the current user (Unix), contains unknown fields, exceeds `4 KiB`, or names a file whose canonicalized name is not `downdeck-daemon[.exe]`
- **THEN** `start_daemon` MUST fail with `internal` and spawn nothing

### Requirement: Restricted Enqueue Surface
`enqueue` SHALL build the daemon request itself and MAY set only `url`, typed `referrer_url`, `source_title`, sanitized `headers`, a sanitized `filename` hint, `tags` (`browser:<kind>`), and `start_paused` (allowed only when `source` is not `intercept`). It MUST NOT forward `dest_dir`, `proxy`, `allow_private_network`, `max_bps`, `max_conns`, `priority_mode`, or `expected_checksum`, and MUST cap batches at `500` items.

#### Scenario: Privileged fields cannot be smuggled
- **WHEN** an `enqueue` item includes `dest_dir`, `proxy`, `allow_private_network: true`, or `max_bps`
- **THEN** the frame MUST be rejected as `invalid_request` (unknown field) and nothing MUST be sent to the daemon

#### Scenario: start_paused rules
- **WHEN** `start_paused: true` is sent with `source: "linkgrabber"`
- **THEN** the job MUST be created paused, and the same flag with `source: "intercept"` MUST be rejected as `invalid_request`

#### Scenario: Private-network targets fail closed to the browser
- **WHEN** an item targets `127.0.0.1`, `169.254.169.254`, or a `*.localhost` name
- **THEN** it MUST appear in `rejected[]` with the daemon's SSRF code and the extension MUST fail open

### Requirement: Session-Scoped Abort and Queue-Full Handling
The host SHALL add to `uncommitted_handoffs` only job IDs from `source: "intercept"` enqueues (`context_menu` and `linkgrabber` jobs are committed on creation; `refresh` never registers a job). `abort_handoff { id }` MUST cancel with `delete_partial` and remove the history row only for IDs in that set, `confirm { commit: true }` is the single commit point, and uncommitted IDs MUST be aborted at session end.

#### Scenario: Abort cancels and removes the orphan
- **WHEN** an intercept `enqueue` returns an id and the extension sends `abort_handoff` before `confirm(commit)`
- **THEN** the daemon job MUST end `Cancelled` with its partial file deleted and its history row removed

#### Scenario: Foreign or committed ids cannot be aborted
- **WHEN** `abort_handoff` names an id created by another session, by the desktop app, or already committed
- **THEN** the host MUST respond `not_abortable` and MUST NOT touch the job

#### Scenario: Manual and LinkGrabber jobs survive port close
- **WHEN** a `context_menu` or `linkgrabber` enqueue succeeded and the session ends (idle port close or crash)
- **THEN** its daemon jobs MUST continue and MUST NOT be aborted, and `abort_handoff` on such an id MUST return `not_abortable`

#### Scenario: Refresh never registers a job
- **WHEN** `refresh` succeeds for an `AwaitingRefresh` download
- **THEN** the id MUST NOT be added to `uncommitted_handoffs` and `abort_handoff` on it MUST return `not_abortable`

#### Scenario: Session ends mid-handoff
- **WHEN** the extension port closes after `enqueue` but before `confirm(commit)`
- **THEN** the host MUST abort that job before exiting

#### Scenario: Saturated queue fails open immediately
- **WHEN** `active_downloads >= max_concurrent_downloads` and an intercept `enqueue` arrives
- **THEN** the host MUST respond `queue_full` without creating a daemon job

#### Scenario: Queued result is non-committable
- **WHEN** an intercept `enqueue` returns a job in state `Queued`
- **THEN** the host MUST report it as non-committable and `confirm(commit)` MUST refuse it

### Requirement: Rate Limits, Pagination, and Sanitized Errors
The host SHALL rate-limit `enqueue` to `20` requests/s with at most `8` requests in flight, paginate lists under the outbound frame cap, and return errors as a closed code enum with fixed messages that never echo attacker text, paths, pipe names, or tokens.

#### Scenario: Flood is throttled
- **WHEN** `100` `enqueue` requests arrive within one second
- **THEN** requests beyond the bucket MUST receive `rate_limited` and the host process MUST remain responsive to `status`

#### Scenario: Large attention list stays under the cap
- **WHEN** `list_attention` has `5,000` matching downloads
- **THEN** every outbound frame MUST be `<= 512 KiB` and `next_cursor` MUST page through all items

#### Scenario: Error text never leaks
- **WHEN** the daemon is unreachable or returns an error
- **THEN** the error frame MUST contain only a fixed English message and a code, never a path, pipe/socket name, token, URL, or header value

### Requirement: Additive Daemon Header Hardening
`POST /v1/downloads` and `POST /v1/downloads/{id}/refresh` SHALL reject request headers containing CR, LF, or NUL, naming `Host`, `Range`, `If-Range`, `Content-Length`, `Transfer-Encoding`, `Accept-Encoding`, `Connection`, `Upgrade`, `TE`, `Expect`, or `Proxy-*`, exceeding `32` headers, or exceeding `16 KiB` total, and MUST NOT break existing valid clients. Cross-origin redirects MUST send only an origin-trimmed `Referer`.

#### Scenario: Colliding framing header is refused
- **WHEN** a client sends `headers: {"Range": "bytes=0-1"}`
- **THEN** the daemon MUST respond `400` with an error envelope and create no job

#### Scenario: Existing CLI usage still works
- **WHEN** `downdeck add --header "Cookie: a=b"` is used
- **THEN** the download MUST be accepted exactly as before

#### Scenario: Referer is origin-trimmed across origins
- **WHEN** a redirect crosses `(scheme, host, port)`
- **THEN** the next hop's `Referer` MUST be the previous origin only (no path or query)

### Requirement: Closed `inspect_stream` RPC and `stream_sniffer` Enqueue Source
`downdeck-native-host` v1 MUST provide only the closed stream RPCs `inspect_stream` and `enqueue_stream` (forwarding URL, optional referrer, consented headers and, for `enqueue_stream`, the optional quality, audio track, file name, folder and source title to `downdeck-daemon` `POST /v1/streams/inspect` and `POST /v1/streams` with `allow_private_network = false`) and allow `source: "stream_sniffer"` on `enqueue` without relaxing sanitizer, rate-limit, or payload-size rules.

#### Scenario: `inspect_stream` blocks unsafe schemes and SSRF destinations
- **WHEN** the extension invokes `inspect_stream` with `javascript:`, `file:`, or `http://127.0.0.1:...`
- **THEN** `downdeck-native-host` / `downdeck-daemon` rejects the request fail-closed with zero manifest bytes fetched or returned.

#### Scenario: `stream_sniffer` enqueue enforces existing `items.len() == 1` and header rules
- **WHEN** the extension sends a `source: "stream_sniffer"` enqueue frame
- **THEN** it applies identical URL sanitization, consent checks, duplicate-header rejection, and `allow_private_network = false` invariants as `intercept`.

#### Scenario: `enqueue_stream` is closed and additive
- **WHEN** an `enqueue_stream` frame contains an unknown field, a duplicate key, a proxy, a private-network flag, or a folder outside the user's own download folder
- **THEN** the host rejects it as `invalid_request` and does not call the daemon.

#### Scenario: Older host
- **WHEN** a newer extension sends `enqueue_stream` to a host that does not know it
- **THEN** the host answers `invalid_request`, and the extension asks the user to update the application without retrying.

#### Scenario: Stream RPCs never start a sidecar
- **WHEN** either stream RPC is used for a site that the native engine does not support
- **THEN** the reason is returned and no `yt-dlp` process is started.
