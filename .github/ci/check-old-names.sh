#!/usr/bin/env bash
# The product was renamed to Downdeck before its first release, without compatibility shims. A
# leftover of a former name (product, binary prefix, bundle ID, partial-file suffix) is a defect:
# it can point at a pipe, a folder or a header that no longer exists. Checks the content and the
# path of every tracked file, and first proves on samples that the rule fires.
set -euo pipefail
cd "$(dirname "$0")/../.."

# Written in pieces, so that this file does not match itself.
OLD="ez""dl|easy[-_ ]?down""load|ed""part"

# History keeps the names it was written with. Nothing else is exempt.
ALLOWED=(':(exclude)openspec/changes/archive/' ':(exclude)docs/benchmarks/')

for sample in "EZ""DL_PORTABLE" "ez""dl-daemon" "EASY"" DOWNLOAD" "EASY""-DOWNLOAD_1.0" \
  "dev.easy""download.vault" "easy""-download.db" "file.ed""part"; do
  grep -Eiq "$OLD" <<<"$sample" || { echo "::error::the old-name rule does not find '${sample}'"; exit 1; }
done
if grep -Eiq "$OLD" <<<"Downdeck downdeck DOWNDECK_ARGS file.ddpart an easy way to download"; then
  echo "::error::the old-name rule matches current names"
  exit 1
fi

count="$(git ls-files -- . "${ALLOWED[@]}" | wc -l)"
[ "$count" -gt 500 ] || { echo "::error::only ${count} files selected; the check would prove nothing"; exit 1; }

bad=0
# `--text`: a name inside a binary file (for example a WebAssembly module) counts too.
# Exit code 1 means "nothing found"; anything higher is a failed search, which proves nothing.
rc=0
found="$(git grep --text -niE "$OLD" -- . "${ALLOWED[@]}" | tr -d '\0' | cut -c1-200)" || rc=$?
[ "$rc" -le 1 ] || { echo "::error::git grep failed with exit code ${rc}"; exit 1; }
if [ -n "$found" ]; then
  echo "$found"
  bad=1
fi
if git ls-files -- . "${ALLOWED[@]}" | grep -iE "$OLD"; then
  bad=1
fi
if [ "$bad" -ne 0 ]; then
  echo "::error::former product names found (listed above)"
  exit 1
fi
echo "OK: no former product name in the content or path of ${count} tracked files (exempt: openspec/changes/archive/, docs/benchmarks/)"
