# container-and-systemd-packaging Specification

## Purpose

Defines the official multi-arch OCI image and hardened `systemd` templates for headless Linux / NAS operation.

## ADDED Requirements

### Requirement: Digest-Pinned Distroless Non-Root Image
The `Dockerfile` MUST use `gcr.io/distroless/cc-debian13:nonroot@sha256:<digest>`, build from digest-pinned stages and copy only the `ezdl-daemon` and `ezdl` binaries into the runtime, run as `USER 65532:65532`, declare `VOLUME /data`, include no shell, compiler, package manager or secret, and MUST fail CI if the base reference lacks a digest.

#### Scenario: Unpinned base rejected
- **WHEN** the `Dockerfile` base image has no `@sha256:` digest
- **THEN** the CI gate fails

#### Scenario: Both architectures run
- **WHEN** the image is run on `linux/amd64` and `linux/arm64`
- **THEN** `ezdl-daemon --version` succeeds on both (arm64 needs glibc 2.39, so base `cc-debian12` is rejected)

### Requirement: Hardened Runtime Compatibility
The image MUST run with `--read-only`, `--cap-drop ALL`, `no-new-privileges` and a non-root user, writing only to its `/data` and `/downloads` volumes and an optional tmpfs `/tmp`, with exec-form `HEALTHCHECK ezdl --portable /data --no-autostart daemon status` and graceful `SIGTERM` handling that exits `0` within `5 s`.

#### Scenario: Hardened start and stop
- **WHEN** the container runs with read-only rootfs, all capabilities dropped and UID `65532`
- **THEN** it reaches ready state and `docker stop` exits `0` in under `5 s`

#### Scenario: Healthcheck without a shell
- **WHEN** the exec-form healthcheck runs
- **THEN** it prints `running pid=… version=… portable=true …` using no shell

### Requirement: No Secrets in Layers, Environment or Build Args
Image layers, `ENV` and build arguments MUST contain no secret; TLS material and keys MUST be supplied as mounted files via flags, and API keys created only against the running container.

#### Scenario: Image secret scan
- **WHEN** CI inspects `docker history` and `docker inspect`
- **THEN** no secret-like value or key material is present

### Requirement: CA Bundle Presence and Base Re-Pinning
The pinned base MUST contain `/etc/ssl/certs/ca-certificates.crt` (spike `S6.3`), and the digest MUST be re-pinned by an explicit reviewed change each release.

#### Scenario: CA bundle exists
- **WHEN** `S6.3` inspects the pinned image
- **THEN** the CA bundle path exists or the milestone adds it before release

### Requirement: Multi-Arch Publishing with Provenance
CI MUST build and smoke-test the image on native `amd64` and `arm64` runners on every run. `release.yml` MUST publish the multi-arch image to GHCR only for a pushed `v*` tag, building `arm64` under QEMU emulation, with `actions/attest` SLSA provenance and an SBOM, tagged by version and commit SHA, with no `latest` tag. The image MUST be `<= 100 MB` uncompressed (CI enforces `<= 60,000,000 B`).

#### Scenario: Release dry run publishes no image
- **WHEN** `release.yml` runs with `dry_run=true`
- **THEN** the OCI publish job is skipped and nothing reaches the registry

#### Scenario: Native smoke on both architectures
- **WHEN** `container-ci` runs
- **THEN** each native runner builds its own image and passes the hardened start, health, memory and stop checks

### Requirement: Hardened systemd Templates
`packaging/systemd/` MUST provide a system unit with `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`, `PrivateDevices=yes`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`, `SystemCallFilter=@system-service` and `ReadWritePaths=`. `CAP_NET_RAW` MUST be documented and off by default.

A user unit MUST also be provided, with `NoNewPrivileges=yes` and `ProtectSystem=full`; it does not hide the home directory, where its downloads go.

#### Scenario: Directives present
- **WHEN** CI lints the unit files
- **THEN** every required directive is present and `CAP_NET_RAW` is absent

#### Scenario: Security score recorded
- **WHEN** spike `S6.8` runs `systemd-analyze security`
- **THEN** the result is recorded in the Phase 6 baseline document
