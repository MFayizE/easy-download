#!/usr/bin/env bash
# Checks the Scoop manifest against the zips it names: `extract_dir`, `bin` and each shortcut must
# exist in them under exactly that name. The licences of the font and the icons must be there too.
#   check-portable.sh <manifests folder> <folder with the built artifacts>
set -euo pipefail
manifest="$1/scoop/bucket/downdeck.json"
rows="$(node -e '
  const m = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
  const notices = ["Manrope-OFL.txt", "Feather-MIT.txt"].map((file) => `licenses/${file}`);
  const names = [m.bin, ".portable", ...notices, ...m.shortcuts.map(([file]) => file)];
  for (const a of Object.values(m.architecture))
    for (const name of names) console.log([a.url.split("/").pop(), `${a.extract_dir}/${name}`].join("\t"));
' "$manifest")"
[ "$(wc -l <<<"$rows")" -ge 10 ] || { echo "::error::nothing to check in $manifest"; exit 1; }
while IFS=$'\t' read -r zip member; do
  # The list is read completely first: with a pipe, an early end of grep would stop unzip.
  members="$(unzip -Z1 "$2/$zip")"
  grep -qxF -- "$member" <<<"$members" || { echo "::error::$zip has no $member"; echo "$members"; exit 1; }
  echo "OK: $zip has $member"
done <<<"$rows"
