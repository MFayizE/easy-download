// Writes the Winget, Scoop, Homebrew-tap and AUR files of one release.
//
//   node packaging/manifests/generate.mjs --version 1.2.3 --dist <folder> --out <folder>
//
// `--dist` holds the built artifacts and their SHA256SUMS. Each file that a manifest names is hashed
// again here, so a wrong SHA256SUMS stops the run. This script publishes nothing.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import {
  LICENSE,
  NAME,
  PRODUCT,
  PUBLISHER,
  REPO,
  WINGET_ID,
  WINGET_SCHEMA,
  checkVersion,
  fail,
  manifestPaths,
  parseSums,
  readArgs,
  runCli,
  selectArtifacts,
  sha256File,
} from "./common.mjs";

const SUMMARY = "Daemon-first cross-platform download manager";

/** Block YAML. Every scalar is a JSON string, which is also a YAML double-quoted scalar. */
export function toYaml(value, indent = "") {
  return Object.entries(value)
    .map(([key, item]) => {
      if (!Array.isArray(item)) return `${indent}${key}: ${JSON.stringify(item)}\n`;
      const rows = item.map((row) => {
        if (typeof row !== "object") return `${indent}- ${JSON.stringify(row)}\n`;
        const text = toYaml(row, `${indent}  `);
        return `${indent}- ${text.slice(indent.length + 2)}`;
      });
      return `${indent}${key}:\n${rows.join("")}`;
    })
    .join("");
}

function wingetFile(kind, body) {
  const schema = `https://aka.ms/winget-manifest.${kind}.${WINGET_SCHEMA}.schema.json`;
  return `# yaml-language-server: $schema=${schema}\n\n${toYaml({
    ...body,
    ManifestType: kind,
    ManifestVersion: WINGET_SCHEMA,
  })}`;
}

function winget(version, artifacts) {
  const head = { PackageIdentifier: WINGET_ID, PackageVersion: version };
  const installer = (arch) => ({
    Architecture: arch,
    InstallerUrl: artifacts[`winget ${arch}`].url,
    InstallerSha256: artifacts[`winget ${arch}`].sha256.toUpperCase(),
  });
  return {
    version: wingetFile("version", { ...head, DefaultLocale: "en-US" }),
    installer: wingetFile("installer", {
      ...head,
      InstallerType: "nullsoft",
      Scope: "user",
      UpgradeBehavior: "install",
      // The Tauri NSIS template registers the uninstaller under the product name.
      ProductCode: PRODUCT,
      Installers: [installer("x64"), installer("arm64")],
    }),
    locale: wingetFile("defaultLocale", {
      ...head,
      PackageLocale: "en-US",
      Publisher: PUBLISHER,
      PublisherUrl: REPO,
      PublisherSupportUrl: `${REPO}/issues`,
      PackageName: PRODUCT,
      PackageUrl: REPO,
      License: LICENSE,
      LicenseUrl: `${REPO}/blob/v${version}/LICENSE-APACHE`,
      ShortDescription: SUMMARY,
      Moniker: NAME,
      Tags: ["downloader", "download-manager", "http"],
      ReleaseNotesUrl: `${REPO}/releases/tag/v${version}`,
    }),
  };
}

function scoop(version, artifacts) {
  const arch = (use, key) => ({
    url: artifacts[use].url,
    hash: artifacts[use].sha256,
    extract_dir: `${NAME}-${key}`,
  });
  const latest = (key) => ({
    url: `${REPO}/releases/download/v$version/${NAME}-portable-${key}.zip`,
  });
  const manifest = {
    version,
    description: SUMMARY,
    homepage: REPO,
    license: LICENSE.replace(" OR ", "|"),
    architecture: {
      "64bit": arch("scoop 64bit", "windows-x86_64"),
      arm64: arch("scoop arm64", "windows-aarch64"),
    },
    bin: "downdeck.exe",
    shortcuts: [["downdeck-desktop.exe", PRODUCT]],
    persist: "data",
    checkver: { github: REPO },
    autoupdate: {
      architecture: {
        "64bit": latest("windows-x86_64"),
        arm64: latest("windows-aarch64"),
      },
      hash: { url: "$baseurl/SHA256SUMS" },
    },
  };
  return `${JSON.stringify(manifest, null, 4)}\n`;
}

function homebrew(version, artifacts) {
  return `cask "${NAME}" do
  arch arm: "aarch64", intel: "x64"

  version "${version}"
  sha256 arm:   "${artifacts["homebrew arm"].sha256}",
         intel: "${artifacts["homebrew intel"].sha256}"

  url "${REPO}/releases/download/v#{version}/Downdeck_#{version}_#{arch}.dmg"
  name "${PRODUCT}"
  desc "Daemon-first download manager"
  homepage "${REPO}"

  depends_on :macos

  app "${PRODUCT}.app"

  caveats <<~EOS
    This build is not signed or notarized by Apple, so macOS blocks its first start.
    To allow it, open System Settings > Privacy & Security and choose "Open Anyway".
  EOS
end
`;
}

function aur(version, artifacts) {
  // A pkgver may not contain a hyphen.
  const pkgver = version.replaceAll("-", "_");
  return `# Maintainer: ${PUBLISHER}
pkgname=${NAME}-bin
pkgver=${pkgver}
pkgrel=1
pkgdesc='${SUMMARY}'
arch=('x86_64' 'aarch64')
url='${REPO}'
license=('${LICENSE}')
depends=('gtk3' 'libayatana-appindicator' 'webkit2gtk-4.1')
provides=('${NAME}')
conflicts=('${NAME}')
options=('!strip' '!debug')
source_x86_64=('${artifacts["aur x86_64"].url}')
source_aarch64=('${artifacts["aur aarch64"].url}')
sha256sums_x86_64=('${artifacts["aur x86_64"].sha256}')
sha256sums_aarch64=('${artifacts["aur aarch64"].sha256}')

package() {
  bsdtar -xf "$srcdir"/data.tar.* -C "$pkgdir"
}
`;
}

/** Relative path -> text. */
export function buildManifests(version, sums) {
  const artifacts = selectArtifacts(version, sums);
  const paths = manifestPaths(version);
  const yaml = winget(version, artifacts);
  return new Map([
    [paths.wingetVersion, yaml.version],
    [paths.wingetInstaller, yaml.installer],
    [paths.wingetLocale, yaml.locale],
    [paths.scoop, scoop(version, artifacts)],
    [paths.homebrew, homebrew(version, artifacts)],
    [paths.aur, aur(version, artifacts)],
  ]);
}

/** Hashes the built files and compares them with SHA256SUMS. */
export async function checkBuiltFiles(version, sums, dist) {
  for (const [use, { file, sha256 }] of Object.entries(selectArtifacts(version, sums))) {
    let actual;
    try {
      actual = await sha256File(join(dist, file));
    } catch (error) {
      fail(`cannot read ${file} (${use}): ${error.code ?? error.message}`);
    }
    if (actual !== sha256) {
      fail(`${file} (${use}) has SHA-256 ${actual}, but SHA256SUMS says ${sha256}`);
    }
  }
}

async function main(argv) {
  const { version, dist, out } = readArgs(argv, ["version", "dist", "out"]);
  checkVersion(version);
  const sums = parseSums(readFileSync(join(dist, "SHA256SUMS"), "utf8"));
  await checkBuiltFiles(version, sums, dist);
  for (const [path, text] of buildManifests(version, sums)) {
    const target = join(out, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
    console.log(`wrote ${path}`);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await runCli(main);
