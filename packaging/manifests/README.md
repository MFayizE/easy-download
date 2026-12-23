# Package-manager manifests

`release.yml` makes the Winget, Scoop, Homebrew and AUR files of each release and attaches them to the workflow run as `package-manager-manifests`. **Nothing is published.** The workflow holds no credential of a package manager; a person reads the files and decides whether to submit them.

| File | Artifact |
| :--- | :--- |
| `winget/manifests/m/MFayizE/EasyDownload/<version>/*.yaml` | NSIS installers, `x64` and `arm64` |
| `scoop/bucket/easy-download.json` | Portable ZIP files, `64bit` and `arm64` |
| `homebrew-tap/Casks/easy-download.rb` | DMG files, Apple silicon and Intel |
| `aur/easy-download-bin/PKGBUILD`, `.SRCINFO` | `.deb` files, `x86_64` and `aarch64` |

## Rules

- Each hash comes from `SHA256SUMS`, and `generate.mjs` hashes the built files again to compare.
- A missing artifact, or one built as another version, stops the run and is named.
- A version must match `[0-9]+.[0-9]+.[0-9]+` with an optional `-` and letters, digits or dots. Anything else is refused, so no text from a tag can reach a manifest.
- `validate.mjs` checks the files against the published schemas in `schemas/` and against `SHA256SUMS`. `native-checks.sh` then runs `brew style`, `ruby -c`, `bash -n` and `makepkg --printsrcinfo`. `check-portable.sh` opens the built portable ZIP files and checks that `extract_dir`, `bin` and the shortcuts of the Scoop file exist in them.

## Where the files may go

| Package manager | State of the rules, 2026-12-23 |
| :--- | :--- |
| Winget community repository | The published rules do not ask for a signature. An unsigned installer can still fail the antivirus scan or the SmartScreen check of the address. |
| Scoop `Main` | **Not eligible**: only non-graphical, well-known developer tools. |
| Scoop `Extras`, or an own bucket | Possible. `Extras` wants an issue first. |
| Official Homebrew cask repository | **Not eligible.** The macOS builds are not signed or notarized by Apple, and Homebrew requires apps to pass Gatekeeper. |
| Own Homebrew tap | Possible. macOS blocks the first start until the user allows the app; the cask says so. |
| AUR | Possible, as `easy-download-bin`. The package has the desktop app, the daemon and the native host, but not `ezdl`. |

The sources of these statements are in the [Phase 7 baseline](../../docs/benchmarks/phase-7-native-media-baseline.md), section 11.

## Try it

```bash
node --test packaging/manifests/manifests.test.mjs
node packaging/manifests/sample-dist.mjs --version 1.2.3 --dist /tmp/dist
node packaging/manifests/generate.mjs --version 1.2.3 --dist /tmp/dist --out /tmp/manifests
node packaging/manifests/validate.mjs --version 1.2.3 --dist /tmp/dist --out /tmp/manifests
```

On Windows, `winget validate --manifest <folder>` checks the Winget files with Winget itself.

The files in `schemas/` are unchanged copies from [microsoft/winget-cli](https://github.com/microsoft/winget-cli/tree/master/schemas/JSON/manifests) (MIT) and [ScoopInstaller/Scoop](https://github.com/ScoopInstaller/Scoop/blob/master/schema.json) (Unlicense or MIT).
