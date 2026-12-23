#!/usr/bin/env bash
# Metered-connection detection belongs to `downdeck-daemon` alone (metered-network-policy,
# "Daemon-Only Detection Code"). Checks the dependency trees of all six Tier-1 targets, and first
# proves with deliberate violations that each rule fires.
set -euo pipefail
cd "$(dirname "$0")/../.."

TARGETS="x86_64-pc-windows-msvc aarch64-pc-windows-msvc x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin"
APPLE_CRATES="block2 objc2 objc2-encode"
METERED='dm-platform/metered'

# tree <workspace: root|desktop> <target> <package> [cargo options]: the crates, one per line, and
# "dm-platform/<feature>" for each feature that cargo resolved for that crate.
tree() {
  local manifest=Cargo.toml
  [ "$1" = desktop ] && manifest=apps/desktop/src-tauri/Cargo.toml
  local target="$2" package="$3"
  shift 3
  local out
  out="$(cargo tree --manifest-path "$manifest" --locked -p "$package" --target "$target" "$@" \
    --color never -e normal,build --prefix none --format '{p} [{f}]' | awk '
      { print $1 }
      $1 == "dm-platform" {
        list = $0; sub(/.*\[/, "", list); sub(/\].*/, "", list)
        count = split(list, features, ",")
        for (i = 1; i <= count; i++) print "dm-platform/" features[i]
      }' | sort -u)"
  grep -qx "$package" <<<"$out" || { echo "vacuous tree: ${package} on ${target}"; return 2; }
  printf '%s\n' "$out"
}

# absent <tree> <what>...: fails and names what is present.
absent() {
  local names="$1" found=0 what
  shift
  for what in "$@"; do
    if grep -qx "$what" <<<"$names"; then
      echo "present: ${what}"
      found=1
    fi
  done
  return "$found"
}

present() {
  if absent "$@" >/dev/null; then
    echo "absent: ${*:2}"
    return 1
  fi
}

# The rules. `$1` is a tree, `$2` its target.
rule_client() { absent "$1" zbus $APPLE_CRATES objc2-exception-helper "$METERED"; }
# Tauri itself needs zbus on Linux and objc2 on macOS, so for the desktop app the rule is the
# feature: it is the only way to our detection code.
rule_desktop() { absent "$1" "$METERED"; }
rule_daemon() {
  present "$1" "$METERED" || return 1
  absent "$1" objc2-exception-helper || return 1
  case "$2" in
    *-apple-darwin)
      absent "$1" zbus || return 1
      local crate
      for crate in $APPLE_CRATES; do present "$1" "$crate" || return 1; done
      ;;
    *-linux-*) absent "$1" $APPLE_CRATES && present "$1" zbus ;;
    *) absent "$1" zbus $APPLE_CRATES ;;
  esac
}

# must_fail <what is violated> <expected finding> <rule> <tree> <target>
must_fail() {
  local out
  if out="$("$3" "$4" "$5")"; then
    echo "::error::the metered gate missed a deliberate violation: $1"
    return 1
  fi
  grep -qF "$2" <<<"$out" || { echo "::error::$1: expected '$2', got: ${out}"; return 1; }
  echo "caught: $1 (${out//$'\n'/, })"
}

self_test() {
  local linux=x86_64-unknown-linux-gnu mac=aarch64-apple-darwin names
  names="$(tree root "$linux" dm-cli --features dm-platform/metered)"
  must_fail "downdeck with detection on Linux" "$METERED" rule_client "$names" "$linux"
  names="$(tree root "$mac" dm-cli --features dm-platform/metered)"
  must_fail "downdeck with detection on macOS" "present: block2" rule_client "$names" "$mac"
  names="$(tree root "$mac" dm-native-host --features dm-platform/metered)"
  must_fail "native host with detection on macOS" "present: objc2" rule_client "$names" "$mac"
  names="$(tree root "$linux" dm-daemon)"
  must_fail "zbus in a client" "present: zbus" rule_client "$names" "$linux"
  must_fail "a macOS daemon without its crates" "present: zbus" rule_daemon "$names" "$mac"
  must_fail "zbus in a Windows daemon" "present: zbus" rule_daemon "$names" x86_64-pc-windows-msvc
  names="$(tree root "$mac" dm-daemon)"
  must_fail "Apple crates in a Linux daemon" "present: block2" rule_daemon "$names" "$linux"
  # Cargo cannot even resolve this one while the two lock files hold different zbus versions.
  names="$(tree desktop "$linux" downdeck-desktop)"$'\n'"$METERED"
  must_fail "desktop app with detection" "$METERED" rule_desktop "$names" "$linux"
  # The desktop app really has this crate on macOS, through Tauri.
  names="$(tree desktop "$mac" downdeck-desktop)"$'\n'"$METERED"
  must_fail "objc2-exception-helper in the daemon" "present: objc2-exception-helper" rule_daemon "$names" "$mac"
}

check_target() {
  local target="$1" names spec finding
  fail() { echo "::error::${target}: $1: ${finding}"; return 1; }
  for spec in dm-core dm-plugins dm-native-host dm-cli "dm-cli --no-default-features"; do
    # shellcheck disable=SC2086 # "<package> [options]"
    names="$(tree root "$target" $spec)"
    finding="$(rule_client "$names" "$target")" || fail "$spec"
  done
  names="$(tree desktop "$target" downdeck-desktop)"
  finding="$(rule_desktop "$names" "$target")" || fail downdeck-desktop
  for spec in dm-daemon "dm-daemon --features remote,web-ui" "dm-daemon --features plugins"; do
    # shellcheck disable=SC2086 # "<package> [options]"
    names="$(tree root "$target" $spec)"
    finding="$(rule_daemon "$names" "$target")" || fail "$spec"
  done
  echo "OK: ${target}: detection is in downdeck-daemon only"
}

self_test
for target in $TARGETS; do check_target "$target"; done
echo "OK: zbus, block2, objc2, objc2-encode, objc2-exception-helper and dm-platform/metered stay where they belong on all 6 Tier-1 targets"
