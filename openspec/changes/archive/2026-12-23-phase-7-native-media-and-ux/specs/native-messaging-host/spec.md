# native-messaging-host Delta Specification

## MODIFIED Requirements

### Requirement: Closed `inspect_stream` RPC and `stream_sniffer` Enqueue Source
`ezdl-native-host` v1 MUST provide only the closed stream RPCs `inspect_stream` and `enqueue_stream` (forwarding URL, optional referrer, consented headers and, for `enqueue_stream`, the optional quality, audio track, file name, folder and source title to `ezdl-daemon` `POST /v1/streams/inspect` and `POST /v1/streams` with `allow_private_network = false`) and allow `source: "stream_sniffer"` on `enqueue` without relaxing sanitizer, rate-limit, or payload-size rules.

#### Scenario: `inspect_stream` blocks unsafe schemes and SSRF destinations
- **WHEN** the extension invokes `inspect_stream` with `javascript:`, `file:`, or `http://127.0.0.1:...`
- **THEN** `ezdl-native-host` / `ezdl-daemon` rejects the request fail-closed with zero manifest bytes fetched or returned.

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
