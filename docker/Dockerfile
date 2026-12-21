# EASY DOWNLOAD daemon image: ezdl-daemon (remote + embedded Web UI) and the thin `ezdl` CLI on a
# distroless, non-root runtime. Build from the repository root:
#
#   docker build -f docker/Dockerfile -t easy-download .
#
# Every base image is pinned by content digest (the multi-arch index digest, so the same pin builds
# linux/amd64 and linux/arm64). Re-pin procedure: docs/deployment/docker-and-systemd.md.

# ---- Stage 1: the Web UI (apps/web -> apps/web/dist) --------------------------------------------
FROM node:22-bookworm-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS web-builder
WORKDIR /src/apps/web
COPY apps/web/package.json apps/web/package-lock.json ./
RUN npm ci --ignore-scripts
COPY apps/web/ ./
RUN npm run build

# ---- Stage 2: the Rust binaries ------------------------------------------------------------------
# Debian 12 (glibc 2.36) builder: binaries it links run on any glibc >= 2.36, including the Debian 13
# (glibc 2.41) distroless runtime below. The checks at the end of the stage enforce that.
FROM rust:1.100-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS rust-builder
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY benches ./benches
COPY --from=web-builder /src/apps/web/dist ./apps/web/dist
RUN cargo build --locked --profile dist -p dm-daemon --features remote,web-ui \
 && install -D target/dist/ezdl-daemon /out/usr/local/bin/ezdl-daemon \
 && cargo build --locked --profile dist -p dm-cli --no-default-features \
 && install -D target/dist/ezdl /out/usr/local/bin/ezdl
# The runtime image has libc / libm / libgcc_s only: refuse any other shared library, and any symbol
# newer than the runtime's glibc (2.41).
RUN for b in /out/usr/local/bin/ezdl-daemon /out/usr/local/bin/ezdl; do \
      extra="$(ldd "$b" | awk '{print $1}' | grep -vE '^(linux-vdso|ld-linux|libc\.so|libm\.so|libgcc_s\.so|libdl\.so|libpthread\.so|librt\.so|libutil\.so|/lib)' || true)"; \
      [ -z "$extra" ] || { echo "unexpected shared libraries in $b: $extra"; exit 1; }; \
      max="$(objdump -T "$b" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n1)"; \
      echo "$b needs glibc <= ${max}"; \
      [ "$(printf '%s\n' "$max" 2.41 | sort -V | tail -n1)" = "2.41" ] || { echo "$b needs glibc ${max} > 2.41"; exit 1; }; \
    done
# Owned state directories for the non-root runtime user (copied with their ownership below).
RUN install -d -m 0700 -o 65532 -g 65532 /out/data \
 && install -d -m 0755 -o 65532 -g 65532 /out/downloads

# ---- Stage 3: runtime (distroless, no shell, no package manager, non-root) -----------------------
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS runtime
LABEL org.opencontainers.image.title="EASY DOWNLOAD" \
      org.opencontainers.image.description="Headless EASY DOWNLOAD daemon (remote API + Web UI) on distroless, non-root" \
      org.opencontainers.image.source="https://github.com/MFayizE/easy-download" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.vendor="EASY DOWNLOAD"
COPY --from=rust-builder /out/usr/local/bin/ezdl-daemon /usr/local/bin/ezdl-daemon
COPY --from=rust-builder /out/usr/local/bin/ezdl /usr/local/bin/ezdl
COPY --from=rust-builder --chown=65532:65532 /out/data /data
COPY --from=rust-builder --chown=65532:65532 /out/downloads /downloads
ENV EZDL_PORTABLE=/data
USER 65532:65532
EXPOSE 8443
STOPSIGNAL SIGTERM
VOLUME ["/data", "/downloads"]
# Exec forms only: PID 1 is the daemon itself (it receives SIGTERM directly) and no shell exists.
ENTRYPOINT ["/usr/local/bin/ezdl-daemon"]
CMD ["--foreground", "--portable", "/data"]
# Local health probe over the daemon's OS-secured IPC socket: no TCP port, no credential, no curl.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD ["/usr/local/bin/ezdl", "--portable", "/data", "--no-autostart", "daemon", "status"]
