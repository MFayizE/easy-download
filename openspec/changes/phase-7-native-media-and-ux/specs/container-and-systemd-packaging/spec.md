# container-and-systemd-packaging Delta Specification

## MODIFIED Requirements

### Requirement: Digest-Pinned Distroless Non-Root Image
The `Dockerfile` MUST use `gcr.io/distroless/base-nossl-debian13:nonroot@sha256:<digest>`, build from digest-pinned stages and copy into the runtime only the `ezdl-daemon` and `ezdl` binaries plus `libgcc_s.so.1` and `libz.so.1` from a digest-pinned Debian 13 image, run as `USER 65532:65532`, declare `VOLUME /data`, include no shell, compiler, package manager or secret, and MUST fail CI if the base reference lacks a digest.

#### Scenario: Unpinned base rejected
- **WHEN** the `Dockerfile` base image has no `@sha256:` digest
- **THEN** the CI gate fails

#### Scenario: Both architectures run
- **WHEN** the image is run on `linux/amd64` and `linux/arm64`
- **THEN** `ezdl-daemon --version` succeeds on both (arm64 needs glibc 2.39, so base `cc-debian12` is rejected)

#### Scenario: Copied libraries stay visible to scanners
- **WHEN** a software inventory is generated for the image
- **THEN** it lists the packages that own `libgcc_s.so.1` and `libz.so.1` with their versions, and their license files are present

#### Scenario: No TLS library in the image
- **WHEN** the image file list is checked
- **THEN** it contains no `libssl`, `libcrypto` or `libstdc++`

#### Scenario: Missing shared library fails the build
- **WHEN** a shipped binary links a library that is not in the runtime image
- **THEN** the image build fails

## ADDED Requirements

### Requirement: Image Size Budget
The uncompressed image MUST be `<= 60,000,000 B` on `linux/amd64` and `linux/arm64`. CI SHALL record the size for both. The growth of the `linux/arm64` image during Phase 7, measured from the first image on the new base, MUST be `<= 1,500,000 B` (`48,504,871 B` in total).

#### Scenario: Size gate
- **WHEN** either image exceeds its limit
- **THEN** the container job fails

### Requirement: MCP Excluded From the Image
The `ezdl` binary in the image MUST be built without the MCP server.

#### Scenario: Command absent
- **WHEN** the container job runs `ezdl mcp --help` in the image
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
