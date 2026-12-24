#!/usr/bin/env bash
# Runtime image checks (spike S7.5, rule RF-4). Used by CI `container-ci` and runnable by hand:
#
#   bash docker/check-runtime-image.sh <image> <amd64|arm64>
#
# 1. The image has no OpenSSL or libstdc++, and has the two copied libraries with their package
#    status and license files, and the licences of the font and the icons of the Web UI.
# 2. Prints the unpacked size (sum of file sizes in the exported root filesystem).
# 3. Runs the official yt-dlp and Deno builds in the hardened container with /tmp mounted noexec,
#    with and without TMPDIR on the data volume, and prints all four outcomes. The documented setting
#    (TMPDIR on the data volume) must work.
set -euo pipefail
# Git Bash on Windows: do not rewrite container paths in docker arguments (host paths stay converted).
docker() { MSYS_NO_PATHCONV=1 command docker "$@"; }

image="${1:?image}"
arch="${2:?amd64|arm64}"

YTDLP_VERSION=2026.12.12
DENO_VERSION=v2.9.9
case "$arch" in
  amd64)
    triplet=x86_64-linux-gnu
    ytdlp_asset=yt-dlp_linux
    ytdlp_sha=57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a
    deno_asset=deno-x86_64-unknown-linux-gnu.zip
    deno_sha=96d071a7efe3104f3aab665ea4cfd7be8268a9b0e1ecdb4648b0108da91dd909
    ;;
  arm64)
    triplet=aarch64-linux-gnu
    ytdlp_asset=yt-dlp_linux_aarch64
    ytdlp_sha=13bfe554bc33a4c476a57f95484ddc3003a67d57381002ce2193005b84cbb81a
    deno_asset=deno-aarch64-unknown-linux-gnu.zip
    deno_sha=038787cef2029b4c8260abfea17bbfd7b7af2d62e023d4d629d0006848c36df1
    ;;
  *) echo "unknown arch $arch" >&2; exit 2 ;;
esac

fail() { echo "::error::$*"; exit 1; }

work="$(mktemp -d)"
volume="downdeck-s75-$$"
cleanup() {
  docker volume rm -f "$volume" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

# ---- 1 + 2: contents and size -----------------------------------------------------------------
cid="$(docker create --platform "linux/${arch}" "$image")"
docker export "$cid" >"$work/rootfs.tar"
docker rm "$cid" >/dev/null
tar -tvf "$work/rootfs.tar" >"$work/listing.txt"
size="$(awk '{ s += $3 } END { printf "%d", s }' "$work/listing.txt")"
files="$(awk '{ print $6 }' "$work/listing.txt")"
echo "S7.5 ${arch} unpacked image size: ${size} bytes"

forbidden="$(grep -E '(^|/)(libssl|libcrypto|libstdc\+\+)[^/]*\.so' <<<"$files" || true)"
[ -z "$forbidden" ] || fail "forbidden library in the image: ${forbidden}"
echo "S7.5 ${arch}: 0 libssl / libcrypto / libstdc++ files"

for f in \
  "usr/lib/${triplet}/libgcc_s.so.1" \
  "usr/lib/${triplet}/libz.so.1" \
  var/lib/dpkg/status.d/libgcc-s1 \
  var/lib/dpkg/status.d/gcc-14-base \
  var/lib/dpkg/status.d/zlib1g \
  usr/share/doc/gcc-14-base/copyright \
  usr/share/doc/zlib1g/copyright \
  usr/share/doc/downdeck/licenses/Manrope-OFL.txt \
  usr/share/doc/downdeck/licenses/Feather-MIT.txt; do
  grep -qxF "$f" <<<"$files" || fail "missing from the image: $f"
done
for pkg in libgcc-s1 zlib1g; do
  version="$(tar -xOf "$work/rootfs.tar" "var/lib/dpkg/status.d/${pkg}" | awk '/^Version:/ { print $2 }')"
  [ -n "$version" ] || fail "no version recorded for ${pkg}"
  echo "S7.5 ${arch} inventory: ${pkg} ${version}"
done

# ---- 3: sidecars with /tmp noexec --------------------------------------------------------------
mkdir -p "$work/dl" "$work/seed/probe/tmp"
curl -sSfL --retry 3 --max-time 180 -o "$work/seed/probe/yt-dlp" \
  "https://github.com/yt-dlp/yt-dlp/releases/download/${YTDLP_VERSION}/${ytdlp_asset}"
curl -sSfL --retry 3 --max-time 180 -o "$work/dl/deno.zip" \
  "https://github.com/denoland/deno/releases/download/${DENO_VERSION}/${deno_asset}"
echo "${ytdlp_sha}  $work/seed/probe/yt-dlp" | sha256sum -c - >/dev/null || fail "yt-dlp checksum"
echo "${deno_sha}  $work/dl/deno.zip" | sha256sum -c - >/dev/null || fail "deno checksum"
unzip -q "$work/dl/deno.zip" deno -d "$work/seed/probe"

docker volume create "$volume" >/dev/null
seed="$(docker create --platform "linux/${arch}" -v "${volume}:/data" "$image")"
# Stream the files in with the runtime user as owner and the execute bit set.
tar -C "$work/seed" --owner=65532 --group=65532 --mode=0700 -cf - probe | docker cp -a - "${seed}:/data"
docker rm "$seed" >/dev/null

hard=(--rm --platform "linux/${arch}" --read-only --cap-drop=ALL --security-opt=no-new-privileges:true
  --tmpfs /tmp:size=64m,noexec,nosuid,nodev --user 65532:65532 --pids-limit 256 --memory 512m
  -v "${volume}:/data")

probe() { # <label> <binary> [docker run options...]
  local label="$1" bin="$2" out rc=0
  shift 2
  out="$(docker run "${hard[@]}" "$@" --entrypoint "/data/probe/${bin}" "$image" --version 2>&1)" || rc=$?
  echo "S7.5 ${arch} ${label}: exit ${rc}: $(tr -d '\r' <<<"$out" | grep -v '^$' | head -n1 | cut -c1-200)"
  return "$rc"
}

probe "yt-dlp, /tmp noexec, no TMPDIR     " yt-dlp || true
probe "yt-dlp, /tmp noexec, TMPDIR=/data  " yt-dlp -e TMPDIR=/data/probe/tmp \
  || fail "yt-dlp does not start with TMPDIR on the data volume"
probe "deno,   /tmp noexec, no TMPDIR     " deno || fail "deno does not start"
probe "deno,   /tmp noexec, TMPDIR=/data  " deno -e TMPDIR=/data/probe/tmp \
  || fail "deno does not start with TMPDIR on the data volume"
echo "OK: ${arch} runtime image checks passed"
