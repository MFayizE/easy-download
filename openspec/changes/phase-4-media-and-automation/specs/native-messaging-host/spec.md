## ADDED Requirements

### Requirement: Closed `inspect_stream` RPC and `stream_sniffer` Enqueue Source
`ezdl-native-host` v1 MUST add only the closed `inspect_stream` RPC (forwarding URL, optional referrer, and consented headers to `ezdl-daemon` `POST /v1/media/inspect` with `allow_private_network = false`) and allow `source: "stream_sniffer"` on `enqueue` without relaxing sanitizer, rate-limit, or payload-size rules.

#### Scenario: `inspect_stream` blocks unsafe schemes and SSRF destinations
- **WHEN** the extension invokes `inspect_stream` with `javascript:`, `file:`, or `http://127.0.0.1:...`
- **THEN** `ezdl-native-host` / `ezdl-daemon` rejects the request fail-closed with zero manifest bytes fetched or returned.

#### Scenario: `stream_sniffer` enqueue enforces existing `items.len() == 1` and header rules
- **WHEN** the extension sends a `source: "stream_sniffer"` enqueue frame
- **THEN** it applies identical URL sanitization, consent checks, duplicate-header rejection, and `allow_private_network = false` invariants as `intercept`.
