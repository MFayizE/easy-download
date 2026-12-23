# daemon-ipc-and-cli Delta Specification

## ADDED Requirements

### Requirement: Native Stream Routes
The daemon SHALL provide `POST /v1/streams/inspect` and `POST /v1/streams` for the native engine. Neither MUST start another program. Inspection SHALL return qualities, audio tracks, duration, an estimated size when known, and either support or a specific refusal reason. A refusal because of DRM SHALL be marked with `drm_protected`.

#### Scenario: Inspect and enqueue
- **WHEN** a client inspects a supported stream and enqueues one returned quality and audio track
- **THEN** one download is created with the normal states, events, pause, resume and cancel

#### Scenario: Only the address is given
- **WHEN** a client sends only `url` and leaves out `variant_id`, `audio_id`, `source_title`, `filename`, `dest_dir`, `referrer_url`, `headers`, `proxy`, `allow_private_network` and `start_paused`
- **THEN** the request is valid, and the best supported quality and the default audio track are saved

#### Scenario: Unsupported stream
- **WHEN** a client enqueues a DRM-protected or live stream
- **THEN** the response is a typed error and no download is created

#### Scenario: Unknown field
- **WHEN** either request contains an unknown field
- **THEN** the response is `400` and nothing is fetched

### Requirement: Additive Phase 7 Routes
The daemon SHALL add `POST /v1/sidecars/{name}/check-update`, `POST /v1/sidecars/{name}/rollback`, `GET /v1/downloads/{id}/diagnostics`, `GET /v1/folders/recent`, `GET /v1/downloads/{id}/receipt`, `GET|POST /v1/signing-keys`, `DELETE /v1/signing-keys/{id}`, `GET|POST /v1/remotes`, `DELETE /v1/remotes/{id}` and `POST /v1/downloads/{id}/handoff`. Existing routes, fields and access classes MUST keep their meaning. New fields on existing types MUST be optional.

#### Scenario: Sidecar update check and rollback
- **WHEN** a remote caller of any scope uses either sidecar route
- **THEN** the response is `404`, as for every local-only route

#### Scenario: Older client
- **WHEN** a client from the previous release uses the new daemon
- **THEN** every request that worked before still works

#### Scenario: Older daemon
- **WHEN** a new client changes an old setting on a daemon from the previous release
- **THEN** the request contains no new field and succeeds

#### Scenario: Unknown identifier
- **WHEN** a new route receives an identifier that does not exist
- **THEN** the response is `404` with the standard error envelope

### Requirement: Host-Limited Enqueue
An enqueue request for `http` or `https` MAY contain a list of `1` to `16` allowed hosts. When it does, the daemon MUST refuse the initial URL and every redirect whose host is not an exact match.

#### Scenario: Redirect leaves the list
- **WHEN** an allowed host redirects to a host that is not in the list
- **THEN** the download fails before contacting that host

### Requirement: Phase 7 CLI Commands
`ezdl` SHALL add `add --curl -`, `mcp`, `stream inspect|add`, `why <ID>`, `receipt export|verify`, `signing-key list|add|remove`, `remotes list|add|remove`, `handoff <ID> <REMOTE>`, and `sidecar check-update|update|rollback`. Commands for local-only routes MUST fail with code `2` under `--remote`, before connecting. A remote API key MUST be read from an environment variable or standard input, never from an argument.

#### Scenario: Local-only command under `--remote`
- **WHEN** a user runs `ezdl --remote https://nas.example signing-key list`
- **THEN** the command exits with code `2` and no connection is made

#### Scenario: Header consent in the CLI
- **WHEN** a user runs `ezdl handoff <ID> <REMOTE>` without `--send-headers`
- **THEN** no request header is sent to the remote

#### Scenario: API key as an argument
- **WHEN** a user tries to pass a remote API key as an argument to `ezdl remotes add`
- **THEN** the command is refused and explains the supported methods
