// Writes a stand-in release folder for the checks in CI; each file's content is its own name.
//
//   node packaging/manifests/sample-dist.mjs --version 1.2.3 --dist <folder>
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { checkVersion, readArgs, runCli } from "./common.mjs";

export const sampleNames = (version) => [
  `EASY-DOWNLOAD_${version}_x64-setup.exe`,
  `EASY-DOWNLOAD_${version}_arm64-setup.exe`,
  `EASY-DOWNLOAD_${version}_x64_en-US.msi`,
  `EASY-DOWNLOAD_${version}_aarch64.dmg`,
  `EASY-DOWNLOAD_${version}_x64.dmg`,
  `EASY-DOWNLOAD_${version}_amd64.deb`,
  `EASY-DOWNLOAD_${version}_arm64.deb`,
  `EASY-DOWNLOAD-${version}-1.x86_64.rpm`,
  "easy-download-portable-windows-x86_64.zip",
  "easy-download-portable-windows-aarch64.zip",
  "easy-download-portable-linux-x86_64.tar.gz",
  "latest.json",
];
export const sampleHash = (name) => createHash("sha256").update(name).digest("hex");
export const sampleSums = (names) => names.map((name) => `${sampleHash(name)}  ${name}\n`).join("");

export function writeSampleDist(dir, names) {
  mkdirSync(dir, { recursive: true });
  for (const name of names) writeFileSync(join(dir, name), name);
  writeFileSync(join(dir, "SHA256SUMS"), sampleSums(names));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  await runCli((argv) => {
    const { version, dist } = readArgs(argv, ["version", "dist"]);
    writeSampleDist(dist, sampleNames(checkVersion(version)));
  });
}
