# Downdeck daemon image: downdeck-daemon (remote + embedded Web UI) and the thin `downdeck` CLI on a
# distroless, non-root runtime. Build from the repository root:
#
#   docker build -f docker/Dockerfile -t downdeck .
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
 && install -D target/dist/downdeck-daemon /out/usr/local/bin/downdeck-daemon \
 && cargo build --locked --profile dist -p dm-cli --no-default-features \
 && install -D target/dist/downdeck /out/usr/local/bin/downdeck
# The runtime image has libc / libm and the copied libgcc_s / libz only: refuse any other shared library, and any symbol
# newer than the runtime's glibc (2.41).
RUN for b in /out/usr/local/bin/downdeck-daemon /out/usr/local/bin/downdeck; do \
      extra="$(ldd "$b" | awk '{print $1}' | grep -vE '^(linux-vdso|ld-linux|libc\.so|libm\.so|libgcc_s\.so|libdl\.so|libpthread\.so|librt\.so|libutil\.so|/lib)' || true)"; \
      [ -z "$extra" ] || { echo "unexpected shared libraries in $b: $extra"; exit 1; }; \
      max="$(objdump -T "$b" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n1)"; \
      echo "$b needs glibc <= ${max}"; \
      [ "$(printf '%s\n' "$max" 2.41 | sort -V | tail -n1)" = "2.41" ] || { echo "$b needs glibc ${max} > 2.41"; exit 1; }; \
    done
# Owned state directories for the non-root runtime user (copied with their ownership below).
RUN install -d -m 0700 -o 65532 -g 65532 /out/data \
 && install -d -m 0755 -o 65532 -g 65532 /out/downloads

# ---- Stage 3: the two shared libraries the runtime base lacks ------------------------------------
# base-nossl ships glibc but not libgcc_s (needed by our binaries and Deno) or libz (needed by
# yt-dlp). Take only those two from a pinned Debian 13 distroless image, together with their dpkg
# status entries and license files so that scanners and SBOM tools still see both packages.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS debian-libs

FROM rust:1.100-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS runtime-libs
COPY --from=debian-libs /usr/lib /debian/usr/lib
COPY --from=debian-libs /usr/share/doc /debian/usr/share/doc
COPY --from=debian-libs /var/lib/dpkg/status.d /debian/var/lib/dpkg/status.d
RUN set -eu; \
    lib="usr/lib/$(gcc -print-multiarch)"; \
    install -d "/out/$lib" /out/var/lib/dpkg/status.d /out/usr/share/doc/gcc-14-base /out/usr/share/doc/zlib1g; \
    cp -P "/debian/$lib/libgcc_s.so.1" "/debian/$lib/libz.so.1" /debian/$lib/libz.so.1.* "/out/$lib/"; \
    for pkg in libgcc-s1 gcc-14-base zlib1g; do \
      cp "/debian/var/lib/dpkg/status.d/$pkg" "/debian/var/lib/dpkg/status.d/$pkg.md5sums" /out/var/lib/dpkg/status.d/; \
    done; \
    cp /debian/usr/share/doc/gcc-14-base/copyright /out/usr/share/doc/gcc-14-base/copyright; \
    cp /debian/usr/share/doc/zlib1g/copyright /out/usr/share/doc/zlib1g/copyright; \
    ln -s gcc-14-base /out/usr/share/doc/libgcc-s1; \
    for f in "/out/$lib/libgcc_s.so.1" "/out/$lib/libz.so.1"; do test -e "$f" || { echo "missing $f"; exit 1; }; done

# ---- Stage 4: runtime (distroless, no shell, no package manager, no OpenSSL, non-root) -----------
FROM gcr.io/distroless/base-nossl-debian13:nonroot@sha256:a6d287ece9070d33e24682f426e24c95f3ee30ca5a5ffc0826d6be87aba0441b AS runtime
LABEL org.opencontainers.image.title="Downdeck" \
      org.opencontainers.image.description="Headless Downdeck daemon (remote API + Web UI) on distroless, non-root" \
      org.opencontainers.image.source="https://github.com/MFayizE/downdeck" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.vendor="Downdeck"
COPY --from=runtime-libs /out/ /
# Licences of the font and the icons in the embedded Web UI.
COPY --from=web-builder /src/apps/web/public/licenses /usr/share/doc/downdeck/licenses
COPY --from=rust-builder /out/usr/local/bin/downdeck-daemon /usr/local/bin/downdeck-daemon
COPY --from=rust-builder /out/usr/local/bin/downdeck /usr/local/bin/downdeck
COPY --from=rust-builder --chown=65532:65532 /out/data /data
COPY --from=rust-builder --chown=65532:65532 /out/downloads /downloads
ENV DOWNDECK_PORTABLE=/data
USER 65532:65532
EXPOSE 8443
STOPSIGNAL SIGTERM
VOLUME ["/data", "/downloads"]
# Exec forms only: PID 1 is the daemon itself (it receives SIGTERM directly) and no shell exists.
ENTRYPOINT ["/usr/local/bin/downdeck-daemon"]
CMD ["--foreground", "--portable", "/data"]
# Local health probe over the daemon's OS-secured IPC socket: no TCP port, no credential, no curl.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD ["/usr/local/bin/downdeck", "--portable", "/data", "--no-autostart", "daemon", "status"]
