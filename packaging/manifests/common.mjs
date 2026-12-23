// Shared by the generator and the validator: product facts, input checks and artifact lookup.
// No dependencies, no network access.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";

export const REPO = "https://github.com/MFayizE/easy-download";
export const PRODUCT = "EASY DOWNLOAD";
export const PUBLISHER = "EASY DOWNLOAD Contributors";
export const LICENSE = "MIT OR Apache-2.0";
export const WINGET_ID = "MFayizE.EasyDownload";
export const WINGET_SCHEMA = "1.12.0";
export const NAME = "easy-download";

/** The files a release must contain, by package manager and architecture. */
export const ARTIFACTS = {
  "winget x64": /^EASY-DOWNLOAD_([^_]+)_x64-setup\.exe$/,
  "winget arm64": /^EASY-DOWNLOAD_([^_]+)_arm64-setup\.exe$/,
  "scoop 64bit": /^easy-download-portable-windows-x86_64\.zip$/,
  "scoop arm64": /^easy-download-portable-windows-aarch64\.zip$/,
  "homebrew arm": /^EASY-DOWNLOAD_([^_]+)_aarch64\.dmg$/,
  "homebrew intel": /^EASY-DOWNLOAD_([^_]+)_x64\.dmg$/,
  "aur x86_64": /^EASY-DOWNLOAD_([^_]+)_amd64\.deb$/,
  "aur aarch64": /^EASY-DOWNLOAD_([^_]+)_arm64\.deb$/,
};

export class ManifestError extends Error {}

export function fail(message) {
  throw new ManifestError(message);
}

/** Only this shape reaches a generated file, so no output format needs to escape a version. */
export function checkVersion(version) {
  if (
    typeof version !== "string" ||
    version.length > 64 ||
    !/^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9.]+)?$/.test(version)
  ) {
    fail(`refused version ${JSON.stringify(String(version).slice(0, 80))}`);
  }
  return version;
}

/** Reads the output of `sha256sum`. Any line that is not exactly that is an error. */
export function parseSums(text) {
  const sums = new Map();
  for (const line of text.split(/\r?\n/)) {
    if (line === "") continue;
    const match = /^([0-9a-f]{64}) [ *]([A-Za-z0-9][A-Za-z0-9._+-]*)$/.exec(line);
    if (!match) fail(`unreadable SHA256SUMS line: ${JSON.stringify(line.slice(0, 160))}`);
    if (sums.has(match[2])) fail(`SHA256SUMS lists ${match[2]} twice`);
    sums.set(match[2], match[1]);
  }
  return sums;
}

/** Finds each needed file by its name and checks that it was built for this version. */
export function selectArtifacts(version, sums) {
  checkVersion(version);
  const found = {};
  const problems = [];
  for (const [use, pattern] of Object.entries(ARTIFACTS)) {
    const names = [...sums.keys()].filter((name) => pattern.test(name));
    if (names.length !== 1) {
      problems.push(
        names.length === 0
          ? `no artifact for ${use} (expected a name like ${pattern.source})`
          : `more than one artifact for ${use}: ${names.join(", ")}`,
      );
      continue;
    }
    const built = pattern.exec(names[0])[1];
    if (built !== undefined && built !== version) {
      problems.push(`${names[0]} (${use}) was built as version ${built}, not ${version}`);
      continue;
    }
    found[use] = {
      file: names[0],
      url: `${REPO}/releases/download/v${version}/${names[0]}`,
      sha256: sums.get(names[0]),
    };
  }
  if (problems.length > 0) fail(problems.join("\n"));
  return found;
}

export function sha256File(path) {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    createReadStream(path)
      .on("error", reject)
      .on("data", (chunk) => hash.update(chunk))
      .on("end", () => resolve(hash.digest("hex")));
  });
}

/** Repository path of the three Winget files. */
export function wingetDir(version) {
  const [publisher, name] = WINGET_ID.split(".");
  return `winget/manifests/${publisher[0].toLowerCase()}/${publisher}/${name}/${version}`;
}

export function manifestPaths(version) {
  const dir = wingetDir(version);
  return {
    wingetVersion: `${dir}/${WINGET_ID}.yaml`,
    wingetInstaller: `${dir}/${WINGET_ID}.installer.yaml`,
    wingetLocale: `${dir}/${WINGET_ID}.locale.en-US.yaml`,
    scoop: `scoop/bucket/${NAME}.json`,
    homebrew: `homebrew-tap/Casks/${NAME}.rb`,
    aur: `aur/${NAME}-bin/PKGBUILD`,
  };
}

/** `--name value` pairs; every one is required, nothing else is accepted. */
export function readArgs(argv, names) {
  const values = {};
  for (let i = 0; i < argv.length; i += 2) {
    const name = argv[i]?.startsWith("--") ? argv[i].slice(2) : "";
    if (!names.includes(name) || name in values || argv[i + 1] === undefined) {
      fail(`usage: ${names.map((n) => `--${n} <value>`).join(" ")}`);
    }
    values[name] = argv[i + 1];
  }
  const missing = names.filter((n) => !(n in values));
  if (missing.length > 0) fail(`missing ${missing.map((n) => `--${n}`).join(", ")}`);
  return values;
}

export async function runCli(main) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof ManifestError ? `error: ${error.message}` : error);
    process.exitCode = 1;
  }
}
