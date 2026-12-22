# daemon-ipc-and-cli Delta Specification

## ADDED Requirements

### Requirement: Non-HTTP Resume via Non-Secret Resume Descriptors
`POST /v1/downloads/{id}/resume` and `resume-all` MUST resume Metalink, torrent, SFTP, FTPS and FTP downloads through `start_protocol_job` using a persisted non-secret descriptor and vault credentials at resume time. Descriptors MUST never contain credentials, cookies or tokens and MUST be scrubbed on cancel, delete and completion.

#### Scenario: Paused non-HTTP download resumes
- **WHEN** a paused SFTP, FTPS, FTP, Metalink or torrent download is resumed
- **THEN** it re-enters the shared running registry and completes from its `.edpart` or verified-piece offset

#### Scenario: Kill-switch pause is resumable
- **WHEN** a non-HTTP download is paused by the VPN kill-switch and the interface recovers
- **THEN** `resume` continues it

#### Scenario: Resume data holds no secret
- **WHEN** DB, WAL, SHM and the resume directory are scanned after resume
- **THEN** no vault sentinel or credential appears

#### Scenario: Corrupt descriptor fails cleanly
- **WHEN** a descriptor is missing or corrupted
- **THEN** the download becomes `Failed` with `INTERNAL_ERROR` and the daemon does not panic

### Requirement: Read-Only Peers Endpoint
`GET /v1/downloads/{id}/peers` MUST return connected peer and webseed counts plus per-webseed host for a torrent, MUST expose peer IP addresses only to local IPC callers, and MUST be `read` scope remotely.

#### Scenario: Remote caller sees no peer IPs
- **WHEN** a remote `read` key requests peers
- **THEN** the response has counts and webseed hosts but no peer addresses

#### Scenario: Non-torrent download
- **WHEN** peers are requested for an HTTP download
- **THEN** the response is `200` with `is_torrent: false` and no peers

### Requirement: Local-Only Plugin Routes and CLI
A daemon built with feature `plugins` MUST serve `GET /v1/plugins`, `POST /v1/plugins/install`, `POST /v1/plugins/{id}/enable|disable|extract` and `DELETE /v1/plugins/{id}` on local IPC only, with matching `ezdl plugin list|install|enable|disable|extract|remove|verify` commands. All plugin routes MUST be classed local-only, and a daemon built without the feature MUST answer them with an error and start no plugin process.

#### Scenario: Absent remotely
- **WHEN** any `/v1/plugins*` route is requested on the remote listener
- **THEN** the response is `404`

#### Scenario: Plugin output is sanitized
- **WHEN** `ezdl plugin extract` prints plugin output
- **THEN** terminal control characters are removed

### Requirement: Auth Session and Remote Key Routes
The API MUST add `POST|GET|DELETE /v1/auth/session` (remote listener) and `GET|POST /v1/remote/keys` plus `DELETE /v1/remote/keys/{id8}` (local IPC only), each listed in the scope table with the classes defined in the Phase 6 design.

#### Scenario: Key routes absent remotely
- **WHEN** `/v1/remote/keys` is requested on the remote listener
- **THEN** it is not served

#### Scenario: Session logout clears the cookie
- **WHEN** `DELETE /v1/auth/session` succeeds
- **THEN** the server-side session is destroyed and the cookie is expired
