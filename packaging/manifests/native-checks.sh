#!/usr/bin/env bash
# Runs the package managers' own tools over generated files on Ubuntu, and writes `.SRCINFO`.
# Winget and Scoop have no validator there; validate.mjs checks those files against the published
# schemas, and Ruby's YAML parser confirms their syntax here. Usage: native-checks.sh <out folder>
set -euo pipefail
cd "$1"

find winget -name '*.yaml' -print0 | xargs -0 ruby -ryaml -e '
  abort "expected 3 Winget files, found #{ARGV.size}" unless ARGV.size == 3
  ARGV.each { |file| YAML.safe_load_file(file).fetch("ManifestVersion") }
  puts "Winget YAML: OK"'
ruby -rjson -e 'JSON.parse(File.read(ARGV[0])).fetch("version"); puts "Scoop JSON: OK"' \
  scoop/bucket/easy-download.json

ruby -c homebrew-tap/Casks/easy-download.rb
HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1 \
  /home/linuxbrew/.linuxbrew/bin/brew style homebrew-tap/Casks/easy-download.rb

command -v makepkg >/dev/null || {
  sudo apt-get update -q
  sudo apt-get install -y -q --no-install-recommends makepkg
}
cd aur/easy-download-bin
bash -n PKGBUILD
# makepkg stops when it finds no pacman, although printing needs none.
PACMAN=true makepkg --printsrcinfo > .SRCINFO
test "$(grep -c 'sha256sums_' .SRCINFO)" = 2
echo "PKGBUILD: OK"
