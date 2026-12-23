# mcp-server Specification

## Purpose

Defines `downdeck mcp`, a local stdio server that lets an AI assistant inspect downloads and, only when the user allows it, add, pause or resume them.

## Requirements

### Requirement: Stdio Transport Discipline
`downdeck mcp` SHALL exchange JSON-RPC 2.0 messages over standard input and output, one message per line. Standard output MUST carry only protocol messages; diagnostics MUST go to standard error. An input line MUST be limited to `1 MiB`. The process MUST exit when standard input closes, and MUST NOT open a network listener.

#### Scenario: Clean output
- **WHEN** the daemon is unavailable or a tool fails
- **THEN** standard output contains only valid protocol messages, and any log text is on standard error

#### Scenario: Malformed and oversized input
- **WHEN** the server receives invalid JSON or a line longer than `1 MiB`
- **THEN** it returns a protocol error or discards the line, and continues to answer later requests

#### Scenario: Client disconnects
- **WHEN** standard input closes
- **THEN** the process exits with code `0` within `1 s`

### Requirement: Both Protocol Generations
The server SHALL support revision `2025-11-25` through the `initialize` handshake, and revision `2026-07-28` without a handshake. For `2026-07-28` it MUST implement `server/discover`, MUST read the protocol version and client capabilities from each request's `_meta`, and MUST NOT depend on state from an earlier request.

#### Scenario: Older client
- **WHEN** a client sends `initialize` with `2025-11-25`, then `notifications/initialized` and `tools/list`
- **THEN** the server answers with that version and lists its tools

#### Scenario: Current client
- **WHEN** a client's first message is `tools/call` with `io.modelcontextprotocol/protocolVersion` set to `2026-07-28` in `_meta`
- **THEN** the call succeeds without a previous handshake

#### Scenario: Discovery
- **WHEN** a client calls `server/discover`
- **THEN** the result lists the supported versions and the `tools` capability

#### Scenario: Unsupported version
- **WHEN** a request names an unknown protocol version in `_meta`
- **THEN** the server returns error `-32022` with the requested version and the supported versions

### Requirement: Read-Only by Default
Without further options the server SHALL expose only `list_downloads`, `get_download`, `search_history` and `diagnose_download`. `add_download`, `pause_download` and `resume_download` MUST be available only when the user starts the server with `--allow-write`. This MUST be enforced when a tool is called, not only when tools are listed.

#### Scenario: Write tool absent
- **WHEN** the server runs without `--allow-write` and a client calls `add_download`
- **THEN** the server returns an unknown-tool error and the daemon receives no request

#### Scenario: Write tools allowed
- **WHEN** the server runs with `--allow-write`
- **THEN** exactly seven tools are listed, each with accurate `readOnlyHint` and `destructiveHint` annotations

### Requirement: Permanently Excluded Actions
No option SHALL make the server able to delete or cancel downloads, delete files, change settings or rules, manage sidecars, plugins, vault secrets, signing keys, remote keys or saved remotes, hand off downloads, run power actions, stop the daemon, or accept custom request headers, cookies or proxies.

#### Scenario: Tool list is fixed
- **WHEN** a test compares the tool list and input schemas with the reviewed list
- **THEN** any added tool or input field fails the build

#### Scenario: Extra argument refused
- **WHEN** a client calls `add_download` with `headers`, `proxy`, `allow_private_network` or an unknown field
- **THEN** the call is refused and nothing is enqueued

### Requirement: Constrained Downloads
`add_download` MUST accept only `http` and `https` URLs, MUST save inside the configured download folder, MUST NOT reach private networks, and MUST be limited to `10` calls per minute. When the user gives one or more `--allow-host` values, only those exact hosts SHALL be accepted, including after redirects.

#### Scenario: Internal address refused
- **WHEN** an assistant adds `http://127.0.0.1:8080/` or a host that resolves to a private address
- **THEN** the call fails with `SSRF_BLOCKED`

#### Scenario: Path escape refused
- **WHEN** the requested file name contains a separator, `..` or a drive prefix
- **THEN** the call is refused

#### Scenario: Host outside the allow-list
- **WHEN** the server runs with `--allow-host example.com` and a download on that host redirects to another host
- **THEN** the download fails without contacting the other host

#### Scenario: Rate limit
- **WHEN** a client makes an eleventh `add_download` call within one minute
- **THEN** the call returns a rate-limit error and nothing is enqueued

### Requirement: Safe Tool Output
Tool results SHALL be structured data. They MUST NOT contain request headers, cookies, tokens, URL user information or URL query strings. Control and bidirectional characters MUST be removed from file names, titles and error text. Results MUST be limited to `200` items, with a cursor for more.

#### Scenario: Signed URL
- **WHEN** a download's URL contains a signature or token in its query
- **THEN** no tool result contains that query

#### Scenario: Instruction-like file name
- **WHEN** a file name contains terminal control characters and text that resembles instructions to an assistant
- **THEN** the characters are removed, and the name appears only inside its data field

### Requirement: Local Access and Packaging
The server SHALL reach only the local daemon, over the existing authenticated local connection, and MUST NOT print or return the daemon's token. It SHALL be included in the released `downdeck` and MUST be absent from the `downdeck` in the container image. It MUST add no crate to the dependency tree.

#### Scenario: Container build
- **WHEN** `downdeck mcp` is run inside the container image
- **THEN** the command does not exist

#### Scenario: Remote option refused
- **WHEN** `downdeck --remote https://nas.example mcp` is run
- **THEN** it exits with code `2` before connecting

#### Scenario: First response
- **WHEN** the daemon is running and a client sends its first request
- **THEN** the server answers within `200 ms`
