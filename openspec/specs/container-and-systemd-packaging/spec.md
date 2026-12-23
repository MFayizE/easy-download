# container-and-systemd-packaging Specification

## Purpose

Defines the official multi-arch OCI image and hardened `systemd` templates for headless Linux / NAS operation.

## Requirements

### Requirement: Digest-Pinned Distroless Non-Root Image
The `Dockerfile` MUST use `gcr.io/distroless/base-nossl-debian13:nonroot@sha256:<digest>`, build from digest-pinned stages and copy into the runtime only the `downdeck-daemon` and `downdeck` binaries plus `libgcc_s.so.1` and `libz.so.1` from a digest-pinned Debian 13 image, run as `USER 65532:65532`, declare `VOLUME /data`, include no shell, compiler, package manager or secret, and MUST fail CI if the base reference lacks a digest.

#### Scenario: Unpinned base rejected
- **WHEN** the `Dockerfile` base image has no `@sha256:` digest
- **THEN** the CI gate fails

#### Scenario: Both architectures run
- **WHEN** the image is run on `linux/amd64` and `linux/arm64`
- **THEN** `downdeck-daemon --version` succeeds on both (arm64 needs glibc 2.39, so base `cc-debian12` is rejected)

#### Scenario: Copied libraries stay visible to scanners
- **WHEN** a software inventory is generated for the image
- **THEN** it lists the packages that own `libgcc_s.so.1` and `libz.so.1` with their versions, and their license files are present

#### Scenario: No TLS library in the image
- **WHEN** the image file list is checked
- **THEN** it contains no `libssl`, `libcrypto` or `libstdc++`

#### Scenario: Missing shared library fails the build
- **WHEN** a shipped binary links a library that is not in the runtime image
- **THEN** the image build fails

### Requirement: Hardened Runtime Compatibility
The image MUST run with `--read-only`, `--cap-drop ALL`, `no-new-privileges` and a non-root user, writing only to its `/data` and `/downloads` volumes and an optional tmpfs `/tmp`, with exec-form `HEALTHCHECK downdeck --portable /data --no-autostart daemon status` and graceful `SIGTERM` handling that exits `0` within `5 s`.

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

### Requirement: Image Size Budget
The uncompressed image MUST be `<= 60,000,000 B` on `linux/amd64` and `linux/arm64`. CI SHALL record the size for both. The growth of the `linux/arm64` image during Phase 7, measured from the first image on the new base, MUST be `<= 1,500,000 B` (`48,504,871 B` in total).

#### Scenario: Size gate
- **WHEN** either image exceeds its limit
- **THEN** the container job fails

### Requirement: MCP Excluded From the Image
The `downdeck` binary in the image MUST be built without the MCP server.

#### Scenario: Command absent
- **WHEN** the container job runs `downdeck mcp --help` in the image
- **THEN** it fails as an unknown command

### Requirement: Sidecars Under a Non-Executable Temporary Folder
The documentation and tests MUST cover `yt-dlp` and Deno in a container with a read-only root file system and a `/tmp` mounted `noexec`. If `yt-dlp` cannot start there, the daemon SHALL give it a private temporary folder, owned by the user with mode `0700`, on the data volume. The documentation MUST NOT recommend mounting `/tmp` with execution allowed as the first solution.

#### Scenario: Behaviour recorded
- **WHEN** spike `S7.5` runs `yt-dlp --version` and `deno --version` with `/tmp` mounted `noexec`, with and without `TMPDIR` on the data volume
- **THEN** all four results are recorded, and the documented configuration is one that passed

#### Scenario: Temporary data removed
- **WHEN** a `yt-dlp` job ends, fails or is cancelled
- **THEN** its private temporary folder is removed

#### Scenario: Data volume also non-executable
- **WHEN** the data volume does not allow execution
- **THEN** the job fails with an error that names the cause, and native streams still work
