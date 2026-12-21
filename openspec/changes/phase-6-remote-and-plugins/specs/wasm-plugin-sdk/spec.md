# wasm-plugin-sdk Specification

## Purpose

Defines the sandboxed WASM Plugin SDK: an out-of-process `ezdl-plugin-host` (`crates/dm-plugins`, `wasmi 2.0.6`) that runs signed, user-approved plugins under enforced compile-time limits, fuel and memory caps, deny-by-default capabilities and a `dm-native-host`-grade framed stdio protocol. It is never linked into the Desktop app or the default daemon.

## ADDED Requirements

### Requirement: Out-of-Process Plugin Host Isolated from Default Builds
`ezdl-plugin-host` MUST be a separate binary in the 13th crate `crates/dm-plugins`, spawned by the daemon with a cleared environment and no daemon token, vault secret or API key. `dm-plugins` and `wasmi` MUST NOT appear in the dependency trees of `dm-core`, `dm-cli`, `dm-native-host`, `ezdl-desktop` or the default-feature `ezdl-daemon`.

#### Scenario: Boundary gate on default builds
- **WHEN** CI runs `cargo tree` for `dm-core`, `dm-cli`, `dm-native-host`, `ezdl-desktop` and default `dm-daemon` on all 6 targets
- **THEN** no `dm-plugins` or `wasmi` entry appears

#### Scenario: Host receives no secrets
- **WHEN** the daemon spawns the host
- **THEN** its environment is empty of secrets, only stdin/stdout/stderr are inherited, and no token file path is passed

### Requirement: Enforced Compile-Time Limits and Hardened Engine Config
The host MUST configure `wasmi` with `EnforcedLimits::strict()`, `allow_start_fn(false)`, `consume_fuel(true)` with custom fuel costs, validating `Module::new` only, a `StoreLimits` cap on memory, tables and instances with `trap_on_grow_failure`, and MUST reject `.wasm` files over `8 MiB` by length before reading.

#### Scenario: Start function rejected
- **WHEN** a module declares a `start` function
- **THEN** instantiation fails with `module_rejected` and no guest code runs

#### Scenario: Oversized module rejected before read
- **WHEN** a `.wasm` file larger than `8 MiB` is supplied
- **THEN** the host exits with `module_rejected` without reading the file body

#### Scenario: Structural bomb rejected at compile time
- **WHEN** a module exceeds the strict function, global or segment limits
- **THEN** compilation is refused before instantiation

### Requirement: Fuel, Memory and Wall-Clock Containment
Every call MUST be bounded by fuel (`<= 500,000,000`), linear memory (`<= max_memory_bytes`, default `16 MiB`, max `64 MiB`), output (`<= 1 MiB`) and a wall-clock deadline (`<= 60 s`) enforced by a watchdog that kills the host process; exhaustion MUST yield closed error codes and never affect the daemon.

#### Scenario: Infinite loop trapped by fuel
- **WHEN** a plugin export loops forever
- **THEN** the call fails with `fuel_exhausted` and the daemon stays responsive

#### Scenario: Memory bomb capped
- **WHEN** a plugin calls `memory.grow` beyond its limit
- **THEN** the growth fails or traps and the call returns `memory_exceeded`

#### Scenario: Time bomb killed by watchdog
- **WHEN** a call exceeds its deadline without trapping
- **THEN** the host process is killed and the daemon reports `deadline_exceeded`

### Requirement: Zero WASI and Deny-by-Default Capabilities
v1 MUST link no WASI and expose only declared host functions; capabilities MUST come solely from `PluginCapabilities` (`allowed_hosts`, `read_only_paths`, `max_memory_bytes`, `max_fuel`). Network access MUST be mediated by the daemon through `dm-net` (SSRF policy, `allowed_hosts`, `<= 8 MiB` responses) and file reads MUST be confined to canonical `read_only_paths`; there is no filesystem write or raw socket.

#### Scenario: Undeclared import refused
- **WHEN** a module imports a function the host did not declare
- **THEN** instantiation fails with `capability_denied`

#### Scenario: Fetch outside allowed hosts denied
- **WHEN** a plugin requests a host not in `allowed_hosts` or a private address
- **THEN** the daemon denies the host call and no connection is made

#### Scenario: Path traversal denied
- **WHEN** a plugin reads `../secret` or a symlink leaving `read_only_paths`
- **THEN** the read is refused with `capability_denied`

### Requirement: Framed Stdio Protocol v1
Host IPC MUST use a `u32` little-endian length prefix plus UTF-8 JSON with inbound and outbound caps of `1 MiB` checked before allocation, fatal handling of empty, non-UTF-8, truncated and stalled frames, `reject_duplicate_keys`, JSON depth `<= 64`, `deny_unknown_fields`, closed error codes with fixed messages, and `clippy::print_stdout = "deny"` so only frames reach stdout.

#### Scenario: Oversize frame rejected without allocation
- **WHEN** a frame length prefix exceeds `1 MiB`
- **THEN** the host replies `frame_too_large` once and exits non-zero without allocating the payload

#### Scenario: Duplicate key rejected
- **WHEN** a request contains `"op"` twice
- **THEN** the host returns `invalid_request` and continues the session

#### Scenario: Errors never echo guest data
- **WHEN** a guest returns attacker-controlled text in an error path
- **THEN** the reply carries only a fixed closed-code message

### Requirement: Signed, User-Approved Plugin Packages
A plugin package (`plugin.toml`, `plugin.wasm`, detached Ed25519 `plugin.sig` over `SHA-256(plugin.toml || plugin.wasm)`) MUST be verified before compilation and installed only after explicit approval of its SHA-256 and capability list; versions MUST be monotonic and remote installation MUST require the `admin` scope.

#### Scenario: Tampered module refused
- **WHEN** one byte of `plugin.wasm` is altered after signing
- **THEN** the host returns `signature_invalid` and never compiles the module

#### Scenario: Rollback refused
- **WHEN** an older version of an installed plugin is presented
- **THEN** installation is refused

#### Scenario: Install requires approval
- **WHEN** `ezdl plugin install` is run without `--approve-sha256` matching the package
- **THEN** nothing is installed

### Requirement: Runtime Decision Gate and Size Budget
`wasmi` MUST be the default runtime; `wasmtime 48.x` MAY be adopted only if spike `S6.10` shows `wasmi` too slow, and the `ezdl-plugin-host` binary MUST stay `<= 4,000,000 B` with `wasmi`. Desktop installers MUST remain unchanged within `0.05 MB`.

#### Scenario: Size gate
- **WHEN** the release job measures `ezdl-plugin-host`
- **THEN** CI fails if it exceeds `4,000,000 B`

#### Scenario: Desktop unaffected
- **WHEN** installers are rebuilt with the plugin crate present in the workspace
- **THEN** every installer stays under `20,000,000 B` and within `0.05 MB` of the Phase 5 baseline
