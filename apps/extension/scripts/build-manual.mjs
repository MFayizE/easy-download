// Makes `.output/chrome-mv3-manual` from the production build: the same files, and a `key` in the manifest.
// The key gives the extension a fixed ID when it is loaded from a folder, and the host accepts this ID
// (`MANUAL_EXTENSION_IDS` in ids.rs). The desktop application carries the result.
import { cpSync, readFileSync, rmSync, writeFileSync } from "node:fs";

const from = new URL("../.output/chrome-mv3/", import.meta.url);
const to = new URL("../.output/chrome-mv3-manual/", import.meta.url);
const key = readFileSync(new URL("../manual/manual-public-key.txt", import.meta.url), "utf8").trim();

rmSync(to, { recursive: true, force: true });
cpSync(from, to, { recursive: true });
const manifest = new URL("manifest.json", to);
writeFileSync(manifest, JSON.stringify({ ...JSON.parse(readFileSync(manifest, "utf8")), key }));
