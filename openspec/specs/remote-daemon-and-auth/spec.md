# remote-daemon-and-auth Specification

## Purpose

Defines the opt-in, TLS-only authenticated remote listener of `downdeck-daemon` (Docker / NAS / headless): fail-closed startup, scoped Argon2id-verified API keys, bounded verification cost, cookie sessions with CSRF protection, deny-by-default per-route scopes, trusted-proxy handling and a destination jail. The default daemon remains local-only.

## Requirements

### Requirement: Default-Local-Only and Fail-Closed Remote Startup
The daemon MUST open no TCP listener unless `--listen-remote` is given. It MUST refuse to start (non-zero exit naming the flag) for a non-loopback bind without TLS, loopback plaintext without `--trust-proxy`, a key file readable by group/other, invalid PEM, or zero non-revoked API keys.

#### Scenario: Default daemon opens no TCP socket
- **WHEN** `downdeck-daemon` starts without `--listen-remote`
- **THEN** the process owns no TCP listening socket and only the OS-ACL'd local IPC endpoint is reachable

#### Scenario: Plaintext non-loopback bind refused
- **WHEN** `--listen-remote 0.0.0.0:8443` is given without `--tls-cert`/`--tls-key` and without `--insecure-allow-plaintext-remote`
- **THEN** startup fails with a non-zero exit code and no socket is bound

#### Scenario: Group-readable TLS key refused
- **WHEN** `--tls-key` points to a file with group or world read permission
- **THEN** startup fails before binding and the key bytes are never logged

#### Scenario: No API key means no remote listener
- **WHEN** `--listen-remote` is given and the key store holds zero non-revoked keys
- **THEN** startup fails; there is no anonymous mode

### Requirement: TLS-Only Transport with Explicit Plaintext Overrides
The remote listener MUST use `rustls` with `aws-lc-rs` (no `ring`), TLS 1.2+ with ALPN `h2` and `http/1.1`, a `10 s` handshake timeout and a `256`-connection cap. Non-loopback plaintext MUST require `--insecure-allow-plaintext-remote`, a loud warning and `/v1/health` field `insecure: true`.

#### Scenario: Legacy TLS version refused
- **WHEN** a client offers only TLS 1.0 or 1.1
- **THEN** the handshake fails and no HTTP request is processed

#### Scenario: Plaintext override is visible
- **WHEN** the daemon runs with `--insecure-allow-plaintext-remote`
- **THEN** a warning is logged at startup and `GET /v1/health` reports `insecure: true`

### Requirement: Scoped Argon2id API Keys
Remote credentials MUST be `ddk_<id8>_<secret43>` keys (256-bit random, shown once) whose Argon2id PHC verifier is the only stored form; they MUST be scoped `read`, `control` or `admin` (default `read`), revocable, and never equal to the local file token. Key management routes MUST be reachable only over local IPC.

#### Scenario: Plaintext key never stored
- **WHEN** a key is created and the SQLite DB, WAL and SHM files are scanned
- **THEN** the full key and secret part are absent and only an Argon2id PHC string is present

#### Scenario: Local file token rejected remotely
- **WHEN** a remote request presents the local IPC bearer token
- **THEN** the response is `401` with the uniform unauthorized body

#### Scenario: Key management is local-only
- **WHEN** `POST /v1/remote/keys` is requested on the remote listener
- **THEN** the route is not served (`404`) regardless of scope

### Requirement: Bounded Verification Cost and Verified-Key Cache
Credential inputs over `256` bytes MUST be rejected before Argon2. Verification MUST run in `spawn_blocking` behind a global `Semaphore(4)` with a bounded acquire timeout returning `503`, after the per-IP failure bucket is checked. A verified-key cache (`<= 64` entries, `60 s` TTL, SHA-256 keyed, constant-time linear scan, evicted on revoke and shutdown, never persisted) MAY skip Argon2 on hits.

#### Scenario: Oversized token rejected before hashing
- **WHEN** an `Authorization` value of `257` bytes is sent
- **THEN** the request is rejected without invoking Argon2

#### Scenario: Revocation evicts the cache and sessions immediately
- **WHEN** a cached key with an active cookie session is revoked via local IPC
- **THEN** the very next Bearer request AND the next cookie-session request both receive `401`

#### Scenario: Revocation during an in-flight verification
- **WHEN** a key is revoked while its Argon2 verification is still running
- **THEN** that request receives `401`, and neither the cache nor a session is created for it

#### Scenario: last_used_at writes are throttled
- **WHEN** a client polls with a valid key every second for one minute
- **THEN** `remote_keys.last_used_at` is written at most once

#### Scenario: Argon2 saturation does not lock out cached clients
- **WHEN** four Argon2 verifications are in flight and a cached valid key is presented
- **THEN** the request succeeds from the cache without waiting for a permit

### Requirement: Uniform Failures, Rate Limiting and Lockout
Every credential failure MUST return the same `401` status and body class, and unknown key ids MUST execute a dummy Argon2 verification. Per-IP failures MUST use a `10/min` burst then exponential lockout from `1 min` to `15 min` returning `429` with `Retry-After`.

#### Scenario: Brute force is throttled
- **WHEN** one IP sends `10,000` invalid keys
- **THEN** it receives `429` after the burst and Argon2 is not invoked for locked-out attempts

#### Scenario: No existence oracle
- **WHEN** an unknown key id and a known id with a wrong secret are timed
- **THEN** status, body and latency class are indistinguishable

### Requirement: Cookie Sessions, CSRF and Login Origin Check
`POST /v1/auth/session` MUST require an exact `Origin` equal to `--public-origin`, issue `__Host-downdeck_session[_<suffix>]` (`HttpOnly; Secure; SameSite=Strict; Path=/`, no `Domain`) with a server-side 256-bit id (`<= 64` sessions, `30 min` idle, `12 h` absolute, rotated on login), and require `X-Downdeck-CSRF` plus exact `Origin` on state-changing cookie requests.

#### Scenario: Login from a foreign origin refused
- **WHEN** `POST /v1/auth/session` carries a missing or different `Origin`
- **THEN** the response is `403` and no cookie is set

#### Scenario: Missing CSRF header refused
- **WHEN** a cookie-authenticated `POST /v1/downloads` omits `X-Downdeck-CSRF`
- **THEN** the response is `403` and nothing is enqueued

#### Scenario: Plaintext listener disables cookie login
- **WHEN** the daemon runs with `--insecure-allow-plaintext-remote`
- **THEN** `POST /v1/auth/session` returns `403` and only Bearer API keys authenticate

#### Scenario: No token in URL
- **WHEN** a request URL contains `?token=` or `?key=`
- **THEN** the response is `400` and the value is never logged

### Requirement: Cookie Login Only Over HTTPS
Cookie login MUST be disabled under `--insecure-allow-plaintext-remote`. A plaintext loopback listener MAY serve it only with `--trust-proxy`, when the trusted proxy reports HTTPS.

#### Scenario: Proxy does not vouch for HTTPS
- **WHEN** a login reaches a plaintext loopback listener without the trusted proxy reporting HTTPS
- **THEN** the login is refused

### Requirement: Remote WebSocket Origin Check and Subscriber Sub-Caps
`/v1/events` on the remote listener MUST validate `Origin` and credentials at upgrade and MUST cap remote subscribers at `8` total and `4` per client IP or session inside the global `MAX_WS_SUBSCRIBERS = 32`, leaving at least `24` slots for local clients.

#### Scenario: Cross-site WebSocket refused
- **WHEN** a browser page from another origin opens `/v1/events`
- **THEN** the upgrade is refused with `403`

#### Scenario: Remote flood cannot starve local clients
- **WHEN** remote keys open subscriptions beyond their caps
- **THEN** excess remote upgrades are refused and a local Desktop subscription still succeeds

### Requirement: Deny-by-Default Per-Route Scope Policy
A static table keyed by method and route template MUST classify every route as `public`, `read`, `control`, `admin` or `local-only`; routes absent from the table MUST be unreachable remotely, `admin` routes MUST be served only with `--remote-admin`, and `local-only` routes MUST never be served remotely.

#### Scenario: Every router route has a policy row
- **WHEN** the test enumerates all routes registered by `build_router`
- **THEN** any route lacking a policy row fails the build

#### Scenario: Scope matrix enforced
- **WHEN** each route is called with each scope, with and without `--remote-admin`
- **THEN** only the combinations permitted by the table succeed and all others return `403` or `404`

#### Scenario: Vault readback impossible
- **WHEN** `GET /v1/vault/s3_secret_key` is requested on any transport
- **THEN** the response is `405` and no secret is returned

### Requirement: Trusted Proxy Handling
`X-Forwarded-*` headers MUST be ignored unless `--trust-proxy` is set and `peer_addr` lies in `--trusted-proxy-cidrs` (default `127.0.0.1/32, ::1/128`); the client IP MUST be derived by walking `X-Forwarded-For` right-to-left past trusted entries, and `--trust-proxy` on a non-loopback bind without explicit CIDRs MUST refuse to start.

#### Scenario: Spoofed header ignored without trust
- **WHEN** a direct client sends `X-Forwarded-For: 1.2.3.4` and `--trust-proxy` is off
- **THEN** rate limiting uses the TCP peer address

#### Scenario: Left-most spoof ignored behind a trusted proxy
- **WHEN** a trusted proxy forwards `X-Forwarded-For: 6.6.6.6, 203.0.113.9`
- **THEN** the client IP is `203.0.113.9`

#### Scenario: Untrusted peer cannot use the header
- **WHEN** `peer_addr` is outside the trusted CIDRs
- **THEN** `X-Forwarded-For` is ignored

### Requirement: Remote Destination Jail and Forced Private-Network Denial
For every remote caller, path-bearing routes (`POST /v1/downloads`, `/v1/protocols/metalink`, `/v1/protocols/torrent`, `/v1/media/enqueue`, `/v1/streams`, `PUT /v1/settings`, `POST|PUT /v1/rules`) MUST canonicalize paths and confine them under `--remote-dest-root`, refusing symlink escapes, and `allow_private_network` MUST be forced `false`.

#### Scenario: Path outside the root refused
- **WHEN** a remote `control` key enqueues with `dest_dir` outside `--remote-dest-root`
- **THEN** the response is `400 DEST_OUTSIDE_ROOT` and no row is created

#### Scenario: Symlink escape refused
- **WHEN** `dest_dir` resolves through a symlink to a path outside the root
- **THEN** the request is refused

#### Scenario: Remote SSRF blocked
- **WHEN** a remote caller enqueues `http://169.254.169.254/` or an RFC1918 address
- **THEN** the download is rejected with `SSRF_BLOCKED`

#### Scenario: Remote torrent cannot reach the LAN
- **WHEN** a remote caller adds a torrent with `allow_lan_peers` set
- **THEN** the flag is ignored

#### Scenario: Overflow folder stays inside the root
- **WHEN** a remote caller's download would use an overflow folder outside `--remote-dest-root`
- **THEN** that folder is not used, and the download is refused if it does not fit inside the root

### Requirement: Remote Callers Cannot Pick Another Network Path
A remote enqueue that names a proxy MUST be refused. Remote media inspect and media enqueue MUST refuse URLs that resolve to private, loopback or link-local addresses. Both media routes MUST be `admin` scope, because the sidecar follows redirects that the daemon cannot check.

#### Scenario: Proxy refused
- **WHEN** a remote caller enqueues with a `proxy`
- **THEN** the response is `400 SSRF_BLOCKED` and no row is created

#### Scenario: Media URL to a private address
- **WHEN** a remote caller asks to inspect or enqueue media at an internal address
- **THEN** the request is refused without connecting to it

### Requirement: Remote Callers Cannot Use Local Credentials or File Paths
Remote callers MUST NOT add `ftp`, `ftps`, `sftp`, `s3`, `hf` or `gh` downloads, which sign or log in with vault secrets on a host the URL names. A remote media file name MUST be a plain name: no separators, drive or stream colons, variables, `~`, control characters or dot-only names. A remote media folder MUST NOT contain `%` or `$`.

#### Scenario: FTP refused remotely
- **WHEN** a remote caller enqueues an `ftps://`, `sftp://` or `s3://` URL
- **THEN** the response is `403` and nothing is sent to the host

#### Scenario: Media file name escaping the jail
- **WHEN** a remote caller sets a media file name such as `../x` or `%USERPROFILE%`, or a media folder such as `%(n|..)s/x`
- **THEN** the request is refused with `DEST_OUTSIDE_ROOT`

### Requirement: Remote Actions on Existing Downloads Stay Inside the Jail
A remote refresh, extract, `resume` with `restart_from_zero`, `cancel` with `delete_partial` or delete with `delete_file` MUST be refused when the download's files are outside `--remote-dest-root`. The folder chosen at enqueue, or pinned by a remote refresh, MUST survive a daemon restart and win over the stored row.

#### Scenario: Local download outside the root
- **WHEN** a remote caller extracts, refreshes or cancels with `delete_partial` a local download outside the root
- **THEN** the response is `400 DEST_OUTSIDE_ROOT` and the files are unchanged

#### Scenario: Restart keeps the folder
- **WHEN** a download with a chosen folder has no bytes yet and the daemon restarts
- **THEN** resuming it writes into the chosen folder

#### Scenario: Relative stored folder
- **WHEN** a local download was added with a relative folder and a remote caller refreshes it or deletes its files
- **THEN** the request is refused, because the folder is not under the root

### Requirement: Remote Refresh Carries No Stored Data
A remote refresh MUST send only the headers and referrer in the request, MUST NOT use a stored proxy, and MUST drop the download's private-network opt-in. A download's URL and its request config MUST be replaced and read together, also when requests overlap or the caller disconnects. Downloads other than `http(s)` MUST NOT be refreshable.

#### Scenario: Stored headers stay local
- **WHEN** a remote caller refreshes a download that holds stored headers to a new URL without headers
- **THEN** the new URL receives none of the stored headers

#### Scenario: Overlapping refresh and resume
- **WHEN** a download is refreshed while another request starts it
- **THEN** the URL is only ever requested with the headers of its own refresh

### Requirement: Host-Level Changes Are Local Only
Sidecar install and SFTP host-key approval MUST be `local-only`. A remote post-processing settings update MUST keep the local hook, antivirus and webhook settings.

#### Scenario: Install refused remotely
- **WHEN** a remote `admin` key posts to a sidecar install or host-key approval route
- **THEN** the response is `404`

### Requirement: Revocation Closes Open Event Sockets
Revoking a key MUST close the event WebSockets it opened, not only reject its next request.

#### Scenario: Socket closed
- **WHEN** a key with an open `/v1/events` socket is revoked
- **THEN** the socket closes

### Requirement: Session Cookie Instance Suffix
An operator MAY set an instance suffix of `1` to `16` ASCII letters, digits, `_` or `-` for the session cookie name, so that several daemons can share one host. The `__Host-` prefix, `Path=/` and all other cookie attributes MUST stay the same with a suffix and with `--base-path`.

#### Scenario: Two daemons on one host
- **WHEN** two daemons on the same host use different suffixes
- **THEN** a browser can stay signed in to both, and each accepts only its own cookie

#### Scenario: Cookie attributes under a base path
- **WHEN** the daemon runs with `--base-path /downdeck` and a user signs in
- **THEN** the cookie name starts with `__Host-` and its path is `/`

#### Scenario: Unsafe suffix refused
- **WHEN** the suffix contains any other character or is longer than `16` characters
- **THEN** startup fails with a configuration error

### Requirement: Remote Stream Requests
For remote callers, `POST /v1/streams/inspect` and `POST /v1/streams` MUST require `control` scope, MUST force `allow_private_network` to `false`, MUST refuse a `proxy`, and MUST validate request headers by the same rules as `POST /v1/downloads`. The folder, staging data and output MUST stay inside `--remote-dest-root`, and the space check there MUST allow for twice the media size.

#### Scenario: Internal playlist refused
- **WHEN** a remote caller inspects a playlist at a private address, or a public playlist whose segments are at one
- **THEN** the request fails with `SSRF_BLOCKED` and no connection to that address is made

#### Scenario: Proxy refused
- **WHEN** a remote stream request names a `proxy`
- **THEN** the response is `400 SSRF_BLOCKED` and nothing is fetched

#### Scenario: Folder outside the root
- **WHEN** a remote stream request names a folder outside the root, directly or through a link
- **THEN** the response is `400 DEST_OUTSIDE_ROOT`, and no staging folder is created

#### Scenario: Reserved header
- **WHEN** a remote stream request contains `Host`, `Range`, a `Proxy-*` header, or more than `32` headers
- **THEN** the response is `400` and nothing is fetched

#### Scenario: Not enough space
- **WHEN** a stream of estimated size `N` is requested and less than `2 × N` is free in the root
- **THEN** the request is refused before segments are fetched

#### Scenario: Read key refused
- **WHEN** a `read` key calls either route
- **THEN** the response is `403`

### Requirement: Base Path Removed Before Policy
With `--base-path`, the daemon SHALL serve the Web UI, API and event socket below that path. It MUST remove the prefix exactly once, before routing, authentication and policy. The value MUST start with `/`, MUST NOT end with `/`, MUST be at most `128` characters, and MUST contain only letters, digits, `.`, `_` and `-` between single separators, without dot segments. `downdeck --remote` and saved remotes SHALL accept an `https` URL whose path is a valid base path, and MUST refuse any other path.

#### Scenario: Policy unchanged under a prefix
- **WHEN** the complete route and scope matrix runs with and without `--base-path`
- **THEN** every result is the same

#### Scenario: Path confusion refused
- **WHEN** a request uses `/downdeck/../v1/settings`, `/downdeck%2fv1/settings`, `//downdeck/v1/settings`, `/downdeckx/v1/health` or `/downdeck/downdeck/v1/settings`
- **THEN** the response is `404` or `400` and no handler runs

#### Scenario: Request without the prefix
- **WHEN** `--base-path /downdeck` is set and a client requests `/v1/health`
- **THEN** the response is `404`

#### Scenario: Credential in the URL outside the prefix
- **WHEN** `--base-path /downdeck` is set and a client requests `/downdeck?token=x` or `/v1/health?api_key=x`
- **THEN** the response is `400` with the security headers, not a redirect or `404`

#### Scenario: Invalid value refused at startup
- **WHEN** the value is `downdeck`, `/downdeck/`, `/a/../b` or contains `%`, `?` or `#`
- **THEN** startup fails with a configuration error

### Requirement: Access Classes of Phase 7 Routes
The policy table MUST class `/v1/streams/inspect` and `/v1/streams` as `control`; `/v1/downloads/{id}/diagnostics`, `/v1/downloads/{id}/receipt` and `/v1/folders/recent` as `read`; and sidecar `check-update` and `rollback`, all `/v1/signing-keys` and `/v1/remotes` routes, and `/v1/downloads/{id}/handoff` as `local-only`. For remote callers, `/v1/folders/recent` MUST list only folders inside `--remote-dest-root`.

#### Scenario: Local-only routes hidden
- **WHEN** a remote `admin` key requests each new `local-only` route with `--remote-admin` set
- **THEN** every response is `404`

#### Scenario: Recent folders filtered
- **WHEN** the local user has saved to folders inside and outside the root, and a remote `read` key requests recent folders
- **THEN** only folders inside the root are listed
