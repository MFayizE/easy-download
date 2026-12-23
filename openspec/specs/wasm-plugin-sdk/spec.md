# wasm-plugin-sdk Specification

## Purpose

Defines the sandboxed WASM Plugin SDK: an out-of-process `downdeck-plugin-host` (`crates/dm-plugins`, `wasmi 2.0.6`) that runs signed or explicitly approved plugins under enforced compile-time limits, fuel and memory caps, deny-by-default capabilities and a length-prefixed stdio protocol. It is never linked into the Desktop app or the default daemon.

## Requirements

### Requirement: Out-of-Process Plugin Host Isolated from Default Builds
`downdeck-plugin-host` MUST be a separate binary of the 13th crate `crates/dm-plugins`, built without the `supervisor` feature so that it links no `dm-net`, `dm-db`, `dm-storage`, `dm-postproc`, `dm-protocols`, `dm-ipc`, `dm-platform` or vault code. `dm-plugins` and `wasmi` MUST NOT appear in the dependency trees of `dm-core`, `dm-cli`, `dm-native-host`, `downdeck-desktop` or the default-feature `downdeck-daemon`.

#### Scenario: Boundary gate on default builds
- **WHEN** CI runs `cargo tree` for `dm-core`, `dm-cli`, `dm-native-host`, `downdeck-desktop` and default `dm-daemon` on all 6 targets
- **THEN** no `dm-plugins` or `wasmi` entry appears

#### Scenario: Sandbox binary links no daemon code
- **WHEN** CI runs `cargo tree -p dm-plugins` without features
- **THEN** no daemon, database, network or TLS crate appears

### Requirement: Host Resolution and Spawn
The daemon MUST resolve `downdeck-plugin-host` only as a sibling of its own executable, never through `PATH`, MUST refuse a relative path, a non-file or a link resolving outside that directory, and MUST spawn it with a cleared environment inside a `ProcessTreeGuard`.

#### Scenario: Host never resolved through PATH
- **WHEN** the configured host path is relative, or is a link leaving its directory
- **THEN** the invocation fails with `spawn_failed` and no process is started

### Requirement: Enforced Compile-Time Limits and Hardened Engine Config
The host MUST configure `wasmi` with `EnforcedLimits::strict()`, `allow_start_fn(false)`, `consume_fuel(true)`, validating `Module::new` only, a `ResourceLimiter` capping linear memory at `32 MiB`, table elements at `10,000`, one instance and one memory, and MUST reject `.wasm` files over `8 MiB` by length before reading.

#### Scenario: Start function rejected
- **WHEN** a module declares a `start` function
- **THEN** the call fails with `module_rejected` and no guest code runs

#### Scenario: Oversized module rejected before read
- **WHEN** a `.wasm` file larger than `8 MiB` is supplied
- **THEN** the host answers `module_rejected` without reading the file body

### Requirement: Fuel, Memory and Wall-Clock Containment
Every call MUST be bounded by fuel (default `50,000,000`, at most `500,000,000`), linear memory (`<= 32 MiB`), output (`<= 1 MiB`) and a wall-clock watchdog (default `30 s`) that kills the process tree; exhaustion MUST yield closed error codes and never affect the daemon.

#### Scenario: Infinite loop trapped by fuel
- **WHEN** a plugin export loops forever
- **THEN** the call fails with `fuel_exhausted` and the daemon stays responsive

#### Scenario: Memory bomb capped
- **WHEN** a plugin grows memory beyond `32 MiB`
- **THEN** the guest traps and the call returns `memory_exceeded`

#### Scenario: Time bomb killed by watchdog
- **WHEN** a call exceeds the watchdog
- **THEN** the host process tree is killed, the daemon reports `deadline_exceeded` and no process remains

### Requirement: Zero WASI and Deny-by-Default Capabilities
ABI v1 MUST link no WASI and expose exactly two imports, `env::host_http_get` and `env::host_log`. Network access MUST be mediated by the daemon: the URL host MUST be in the approved `http_get_hosts`, with private networks refused, no cookies or credentials, same-origin redirects only, `<= 2 MiB` responses and at most `10` calls per invocation. There is no filesystem or socket access.

#### Scenario: Undeclared import refused
- **WHEN** a module imports any other function, including WASI
- **THEN** instantiation is refused with `capability_denied`

#### Scenario: Fetch outside allowed hosts denied
- **WHEN** a plugin requests a host not in `http_get_hosts`, or a private address
- **THEN** the daemon denies the call and no connection is made

#### Scenario: Call flood refused
- **WHEN** a plugin makes an eleventh `host_http_get` call
- **THEN** the invocation fails with `capability_limit_exceeded`

### Requirement: Plugin Traffic Follows Daemon Network Policy
Plugin requests MUST go through the daemon's shared `SecureHttpTransport`, so they follow its live DoH resolver, NIC binding and fail-closed VPN kill-switch.

#### Scenario: Armed kill-switch stops plugin traffic
- **WHEN** the VPN kill-switch is armed against a missing interface and a plugin calls `host_http_get`
- **THEN** the fetch fails closed, no name is resolved and no packet is sent

### Requirement: Capability Violations End the Invocation
A capability violation MUST end the invocation and kill the host process tree without depending on the host process to cooperate.

#### Scenario: Violation does not rely on the host
- **WHEN** a host process ignores a capability refusal and keeps running
- **THEN** the daemon returns `capability_denied` at once and kills the process tree

### Requirement: Framed Stdio Protocol v1
Host IPC MUST use a `u32` little-endian length prefix plus UTF-8 JSON with a `1 MiB` cap checked before allocation, fatal handling of empty, non-UTF-8 and truncated frames, `deny_unknown_fields`, duplicate-field rejection, closed error codes with fixed messages, and only frames on stdout. Response bodies larger than one frame MUST be split into chunks, and a host that rejects a chunked response as too large MUST still consume its remaining chunks (bounded at 64) before the next call.

#### Scenario: Oversize frame rejected without allocation
- **WHEN** a frame length prefix exceeds `1 MiB`
- **THEN** the host replies `frame_too_large` and exits non-zero without allocating the payload

#### Scenario: Errors never echo guest data
- **WHEN** a request or guest carries attacker-controlled text into an error path
- **THEN** the reply carries only a closed code

#### Scenario: Over-limit response stays in step
- **WHEN** a chunked response exceeds the guest's limit
- **THEN** the guest receives `-2` and the next `host_http_get` reads its own response

### Requirement: Signed Plugin Packages
A package is `manifest.json` (`<= 64 KiB`, strictly validated) plus the `.wasm` it names. A present Ed25519 signature MUST verify over every non-signature field. Unsigned packages MUST require an explicit opt-in and MUST be marked `unsigned`.

#### Scenario: Forged signature refused
- **WHEN** a manifest carries a signature that does not verify
- **THEN** nothing is installed

### Requirement: Explicit Approval and Local-Only Management
Installation MUST require approval of the module SHA-256. Versions MUST increase and the signer MUST NOT change across upgrades. Plugin management routes MUST be local-only.

#### Scenario: Install requires approval
- **WHEN** an install request lacks the package's SHA-256
- **THEN** only a preview is returned and nothing is installed

#### Scenario: Never remote
- **WHEN** a remote client with any scope calls a `/v1/plugins*` route
- **THEN** the request is refused

### Requirement: Re-Verification Before Every Invocation
The daemon MUST re-check file type, owner-only permissions and SHA-256 immediately before spawning the host.

#### Scenario: Tampered module refused
- **WHEN** an installed `.wasm` is altered
- **THEN** the invocation fails with `tampered_wasm` and no process is spawned

### Requirement: Explicit Extract Invocation
The `extract` hook MUST run only on explicit request: `downdeck plugin extract <id> <url>` over the local-only route `POST /v1/plugins/{id}/extract`. The URL MUST be `http` or `https`, at most `8192` bytes and carry no userinfo. Enqueueing a download MUST NOT run any plugin.

#### Scenario: Extract runs on request
- **WHEN** an enabled extractor is invoked with a URL
- **THEN** its JSON output, call count and fuel use are returned

#### Scenario: Unsafe input refused
- **WHEN** the URL carries credentials or another scheme, or the plugin is disabled
- **THEN** the request fails and no host process is started

### Requirement: Post-Download Hook Metadata
After an HTTP or protocol download completes (media jobs run no hook), the daemon MUST run `post_hook` only for enabled plugins granted `capabilities.read_completed_metadata`; a plugin without it receives nothing. The input holds `filename`, `total_bytes`, `blake3`, `sha256` and `category`, never a full path or origin URL. `sha256` MUST be the digest the daemon verified for the download, or empty when it verified none. Hook failures MUST NOT change the download.

#### Scenario: Capability withheld
- **WHEN** a plugin declares `post_hook` without `read_completed_metadata`
- **THEN** no host process is started for it

#### Scenario: Verified digest passed
- **WHEN** an HTTP download with an expected SHA-256 completes
- **THEN** `post_hook` receives that digest as `sha256`

### Requirement: Size Budget
The `downdeck-plugin-host` `dist` binary MUST stay `<= 4,000,000 B`.

#### Scenario: Size gate
- **WHEN** CI measures `downdeck-plugin-host`
- **THEN** the job fails if it exceeds `4,000,000 B`
