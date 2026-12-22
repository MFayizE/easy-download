# Phase 7 Empirical Baseline — Native Media Engine (Milestone 7.1)

> **Status:** Milestone 7.1 in progress. `S7.5` (container base image and sidecars under a `noexec` `/tmp`) is measured. `S7.1`–`S7.4` follow with the engine code. All local paths are redacted.

---

## 1. `S7.5` — Container base image and sidecars under `noexec` `/tmp`

### 1.1 Base image

`docker/Dockerfile` now uses `gcr.io/distroless/base-nossl-debian13:nonroot` and copies `libgcc_s.so.1` and `libz.so.1` from a pinned `cc-debian13` image, with the dpkg status entries (`libgcc-s1`, `gcc-14-base`, `zlib1g`) and the license files. Digests were resolved live on 2026-12-22 (multi-arch index digests):

| Image | Digest | Role |
| :--- | :--- | :--- |
| `distroless/base-nossl-debian13:nonroot` | `sha256:a6d287ece9070d33e24682f426e24c95f3ee30ca5a5ffc0826d6be87aba0441b` | runtime base |
| `distroless/cc-debian13:nonroot` | `sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd` | source of the two libraries |

The image holds **0** `libssl`, `libcrypto` or `libstdc++` files. Package versions recorded in the image: `libgcc-s1 14.2.0-19`, `zlib1g 1:1.3.dfsg+really1.3.1-1+deb13u1`.

### 1.2 Sidecars in the hardened container

`bash docker/check-runtime-image.sh <image> <arch>` runs the official `yt-dlp` 2026.12.12 and Deno 2.9.9 builds (SHA-256 pinned in the script) from the data volume with `--read-only --cap-drop=ALL --security-opt=no-new-privileges:true --tmpfs /tmp:size=64m,noexec,nosuid,nodev --user 65532:65532`.

| Case | `linux/amd64` | `linux/arm64` |
| :--- | :--- | :--- |
| `yt-dlp --version`, no `TMPDIR` | **exit 255**: `[PYI-1:ERROR] Failed to extract libcrypto.so.3: decompression resulted in return code -1!` | **exit 255**, same message |
| `yt-dlp --version`, `TMPDIR` on the data volume | exit 0 | exit 0 |
| `deno --version`, no `TMPDIR` | exit 0 | exit 0 |
| `deno --version`, `TMPDIR` on the data volume | exit 0 | exit 0 |

**Recommended setting:** keep `/tmp` `noexec`; give the container `TMPDIR` on the data volume when it runs `yt-dlp` (`docs/deployment/docker-and-systemd.md`). The daemon's own private temporary folder for `yt-dlp` is therefore needed (task 2.4, `M7.2`).

Local run: Windows 11 host, Docker Desktop, images made of the real runtime stages without the Rust binaries; `arm64` under QEMU. CI `container-ci` repeats the checks natively on both architectures with the full image.
