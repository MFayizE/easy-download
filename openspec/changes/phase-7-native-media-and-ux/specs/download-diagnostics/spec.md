# download-diagnostics Specification

## Purpose

Defines the "Why is this slow?" explanation: one main cause for a download's current speed, supported by measurements.

## ADDED Requirements

### Requirement: One Evidence-Based Cause
`GET /v1/downloads/{id}/diagnostics` SHALL return one primary cause with the measurements that support it. The causes are: user speed limit, schedule limit, server limit per connection, server throttling, slow disk, metered pause, retries, too few peers, the automatic limit that keeps the connection responsive, not slow, and unknown. When the evidence does not clearly favour one cause, the result MUST be unknown.

#### Scenario: User limit identified
- **WHEN** a download runs at a configured speed limit
- **THEN** the cause is the user speed limit, and the response includes the limit and the measured speed

#### Scenario: Server limit per connection identified
- **WHEN** a server caps each connection at the same speed and total speed rises with more connections
- **THEN** the cause is the server limit per connection

#### Scenario: Throttling identified
- **WHEN** a server answers with `429` or `503` and a retry delay
- **THEN** the cause is server throttling and the response includes the remaining delay

#### Scenario: Unclear evidence
- **WHEN** a download started less than `5 s` ago, or several causes score alike
- **THEN** the cause is unknown and no guess is presented as fact

### Requirement: Passive and Private Diagnostics
Diagnostics MUST use only measurements already taken for the transfer. They MUST NOT send test traffic, contact another host or change the transfer. The response MUST NOT contain the source URL, headers or local paths.

#### Scenario: No additional traffic
- **WHEN** diagnostics are requested repeatedly during a download
- **THEN** the server sees no request that the download would not have made

#### Scenario: Remote response
- **WHEN** a remote `read` key requests diagnostics
- **THEN** the response contains only the identifier and state of the download, the cause, its measurements and a suggested action

### Requirement: Low Cost
A diagnostics request SHALL complete in `< 50 ms` at p95 with `16` active downloads and MUST NOT reduce transfer speed by more than `1 %`.

#### Scenario: Cost measured
- **WHEN** the benchmark polls diagnostics once per second for `16` active downloads
- **THEN** both targets are met
