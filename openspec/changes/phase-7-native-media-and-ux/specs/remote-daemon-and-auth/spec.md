# remote-daemon-and-auth Delta Specification

## MODIFIED Requirements

### Requirement: Cookie Sessions, CSRF and Login Origin Check
`POST /v1/auth/session` MUST require an exact `Origin` equal to `--public-origin`, issue `__Host-ezdl_session[_<suffix>]` (`HttpOnly; Secure; SameSite=Strict; Path=/`, no `Domain`) with a server-side 256-bit id (`<= 64` sessions, `30 min` idle, `12 h` absolute, rotated on login), and require `X-EZDL-CSRF` plus exact `Origin` on state-changing cookie requests.

#### Scenario: Login from a foreign origin refused
- **WHEN** `POST /v1/auth/session` carries a missing or different `Origin`
- **THEN** the response is `403` and no cookie is set

#### Scenario: Missing CSRF header refused
- **WHEN** a cookie-authenticated `POST /v1/downloads` omits `X-EZDL-CSRF`
- **THEN** the response is `403` and nothing is enqueued

#### Scenario: Plaintext listener disables cookie login
- **WHEN** the daemon runs with `--insecure-allow-plaintext-remote`
- **THEN** `POST /v1/auth/session` returns `403` and only Bearer API keys authenticate

#### Scenario: No token in URL
- **WHEN** a request URL contains `?token=` or `?key=`
- **THEN** the response is `400` and the value is never logged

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

## ADDED Requirements

### Requirement: Session Cookie Instance Suffix
An operator MAY set an instance suffix of `1` to `16` ASCII letters, digits, `_` or `-` for the session cookie name, so that several daemons can share one host. The `__Host-` prefix, `Path=/` and all other cookie attributes MUST stay the same with a suffix and with `--base-path`.

#### Scenario: Two daemons on one host
- **WHEN** two daemons on the same host use different suffixes
- **THEN** a browser can stay signed in to both, and each accepts only its own cookie

#### Scenario: Cookie attributes under a base path
- **WHEN** the daemon runs with `--base-path /ezdl` and a user signs in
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
With `--base-path`, the daemon SHALL serve the Web UI, API and event socket below that path. It MUST remove the prefix exactly once, before routing, authentication and policy. The value MUST start with `/`, MUST NOT end with `/`, MUST be at most `128` characters, and MUST contain only letters, digits, `.`, `_` and `-` between single separators, without dot segments. `ezdl --remote` and saved remotes SHALL accept an `https` URL whose path is a valid base path, and MUST refuse any other path.

#### Scenario: Policy unchanged under a prefix
- **WHEN** the complete route and scope matrix runs with and without `--base-path`
- **THEN** every result is the same

#### Scenario: Path confusion refused
- **WHEN** a request uses `/ezdl/../v1/settings`, `/ezdl%2fv1/settings`, `//ezdl/v1/settings`, `/ezdlx/v1/health` or `/ezdl/ezdl/v1/settings`
- **THEN** the response is `404` or `400` and no handler runs

#### Scenario: Request without the prefix
- **WHEN** `--base-path /ezdl` is set and a client requests `/v1/health`
- **THEN** the response is `404`

#### Scenario: Credential in the URL outside the prefix
- **WHEN** `--base-path /ezdl` is set and a client requests `/ezdl?token=x` or `/v1/health?api_key=x`
- **THEN** the response is `400` with the security headers, not a redirect or `404`

#### Scenario: Invalid value refused at startup
- **WHEN** the value is `ezdl`, `/ezdl/`, `/a/../b` or contains `%`, `?` or `#`
- **THEN** startup fails with a configuration error

### Requirement: Access Classes of Phase 7 Routes
The policy table MUST class `/v1/streams/inspect` and `/v1/streams` as `control`; `/v1/downloads/{id}/diagnostics`, `/v1/downloads/{id}/receipt` and `/v1/folders/recent` as `read`; and sidecar `check-update` and `rollback`, all `/v1/signing-keys` and `/v1/remotes` routes, and `/v1/downloads/{id}/handoff` as `local-only`. For remote callers, `/v1/folders/recent` MUST list only folders inside `--remote-dest-root`.

#### Scenario: Local-only routes hidden
- **WHEN** a remote `admin` key requests each new `local-only` route with `--remote-admin` set
- **THEN** every response is `404`

#### Scenario: Recent folders filtered
- **WHEN** the local user has saved to folders inside and outside the root, and a remote `read` key requests recent folders
- **THEN** only folders inside the root are listed
