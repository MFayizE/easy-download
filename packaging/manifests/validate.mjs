// Checks generated files against the published schemas, their syntax, and SHA256SUMS.
//
//   node packaging/manifests/validate.mjs --version 1.2.3 --dist <folder> --out <folder>
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  WINGET_ID,
  WINGET_SCHEMA,
  checkVersion,
  fail,
  manifestPaths,
  parseSums,
  readArgs,
  runCli,
  selectArtifacts,
} from "./common.mjs";
import { checkSchema } from "./schema.mjs";

const SCHEMAS = join(dirname(fileURLToPath(import.meta.url)), "schemas");
const schema = (name) => JSON.parse(readFileSync(join(SCHEMAS, `${name}.json`), "utf8"));

/** Reads the block YAML that the generator writes; anything else is a syntax error. */
export function parseYaml(text) {
  const lines = text.split("\n").filter((line) => line !== "" && !line.startsWith("#"));
  let next = 0;
  const syntax = () => fail(`YAML syntax: ${JSON.stringify(lines[next]?.slice(0, 120) ?? "end of file")}`);
  const scalar = (raw) => {
    try {
      const value = JSON.parse(raw);
      if (typeof value === "string") return value;
    } catch {
      // Reported below.
    }
    return syntax();
  };
  const mapping = (indent) => {
    const result = {};
    while (next < lines.length) {
      const match = /^( *)([A-Za-z0-9]+):(?: (.+))?$/.exec(lines[next]);
      if (!match || match[1].length !== indent) break;
      const [, , key, raw] = match;
      if (Object.hasOwn(result, key)) syntax();
      if (raw !== undefined) {
        result[key] = scalar(raw);
        next += 1;
        continue;
      }
      next += 1;
      const items = [];
      const dash = `${" ".repeat(indent)}- `;
      while (lines[next]?.startsWith(dash)) {
        const rest = lines[next].slice(dash.length);
        if (rest.startsWith('"')) {
          items.push(scalar(rest));
          next += 1;
        } else {
          lines[next] = " ".repeat(indent + 2) + rest;
          items.push(mapping(indent + 2));
        }
      }
      if (items.length === 0) syntax();
      result[key] = items;
    }
    return result;
  };
  const value = mapping(0);
  if (next !== lines.length || lines.length === 0) syntax();
  return value;
}

/** Problems in one release's files; `files` maps each relative path to its text. */
export function checkManifests(version, sums, files) {
  checkVersion(version);
  const artifacts = selectArtifacts(version, sums);
  const paths = manifestPaths(version);
  const errors = [];
  const same = (what, actual, expected) => {
    if (actual !== expected) {
      errors.push(`${what} is ${JSON.stringify(actual ?? null)}, expected ${JSON.stringify(expected)}`);
    }
  };
  const read = (path, parse) => {
    const text = files.get(path);
    if (text === undefined) {
      errors.push(`${path} is missing`);
      return undefined;
    }
    try {
      return parse(text);
    } catch (error) {
      errors.push(`${path}: ${error.message}`);
      return undefined;
    }
  };

  let installer;
  for (const [path, kind] of [
    [paths.wingetVersion, "version"],
    [paths.wingetInstaller, "installer"],
    [paths.wingetLocale, "defaultLocale"],
  ]) {
    const value = read(path, parseYaml);
    if (!value) continue;
    const rules = schema(`winget-${kind}-${WINGET_SCHEMA}`);
    errors.push(...checkSchema(rules, value).map((e) => `${path}: ${e}`));
    // The published schemas ignore unknown fields; the generator writes none.
    for (const key of Object.keys(value)) {
      if (!Object.hasOwn(rules.properties, key)) errors.push(`${path}: unknown field ${key}`);
    }
    same(`${path} PackageIdentifier`, value.PackageIdentifier, WINGET_ID);
    same(`${path} PackageVersion`, value.PackageVersion, version);
    if (kind === "installer") installer = value;
  }
  if (installer) {
    const entries = Array.isArray(installer.Installers) ? installer.Installers : [];
    same("winget installer count", entries.length, 2);
    for (const arch of ["x64", "arm64"]) {
      const entry = entries.find((item) => item.Architecture === arch);
      same(`winget ${arch} URL`, entry?.InstallerUrl, artifacts[`winget ${arch}`].url);
      same(`winget ${arch} hash`, entry?.InstallerSha256?.toLowerCase(), artifacts[`winget ${arch}`].sha256);
    }
  }

  const bucket = read(paths.scoop, JSON.parse);
  if (bucket) {
    errors.push(...checkSchema(schema("scoop"), bucket).map((e) => `${paths.scoop}: ${e}`));
    same("scoop version", bucket.version, version);
    for (const arch of ["64bit", "arm64"]) {
      same(`scoop ${arch} URL`, bucket.architecture?.[arch]?.url, artifacts[`scoop ${arch}`].url);
      same(`scoop ${arch} hash`, bucket.architecture?.[arch]?.hash, artifacts[`scoop ${arch}`].sha256);
    }
  }

  const cask = read(paths.homebrew, String);
  if (cask !== undefined) {
    const get = (what, pattern) => {
      const all = [...cask.matchAll(pattern)];
      if (all.length !== 1) errors.push(`${paths.homebrew}: needs exactly one ${what}`);
      return all[0] ?? [];
    };
    get("cask block", /^cask "[a-z0-9-]+" do\n[^]*\nend\n$/g);
    for (const stanza of ["name", "desc", "homepage", "app"]) {
      get(stanza, new RegExp(`^  ${stanza} "[^"\\n]+"$`, "gm"));
    }
    const [, found] = get("version", /^ {2}version "([^"\n]+)"$/gm);
    same("homebrew version", found, version);
    const [, arm, intel] = get("arch", /^ {2}arch arm: "(\w+)", intel: "(\w+)"$/gm);
    const [, armHash, intelHash] = get(
      "sha256",
      /^ {2}sha256 arm: {3}"([0-9a-f]{64})",\n {9}intel: "([0-9a-f]{64})"$/gm,
    );
    const [, url] = get("url", /^ {2}url "([^"\n]+)"$/gm);
    const expand = (arch) => url?.replaceAll("#{version}", found).replaceAll("#{arch}", arch);
    same("homebrew arm URL", expand(arm), artifacts["homebrew arm"].url);
    same("homebrew intel URL", expand(intel), artifacts["homebrew intel"].url);
    same("homebrew arm hash", armHash, artifacts["homebrew arm"].sha256);
    same("homebrew intel hash", intelHash, artifacts["homebrew intel"].sha256);
  }

  const pkgbuild = read(paths.aur, String);
  if (pkgbuild !== undefined) {
    const get = (name) => {
      const all = [...pkgbuild.matchAll(new RegExp(`^${name}=(.*)$`, "gm"))];
      if (all.length !== 1) errors.push(`${paths.aur}: needs exactly one ${name}`);
      return all[0]?.[1];
    };
    for (const name of ["pkgname", "pkgdesc", "url", "license", "depends"]) get(name);
    same("aur pkgver", get("pkgver"), version.replaceAll("-", "_"));
    same("aur pkgrel", get("pkgrel"), "1");
    same("aur arch", get("arch"), "('x86_64' 'aarch64')");
    for (const arch of ["x86_64", "aarch64"]) {
      same(`aur ${arch} URL`, get(`source_${arch}`), `('${artifacts[`aur ${arch}`].url}')`);
      same(`aur ${arch} hash`, get(`sha256sums_${arch}`), `('${artifacts[`aur ${arch}`].sha256}')`);
    }
    if (!/^package\(\) \{\n[^]*\n\}\n$/m.test(pkgbuild)) errors.push(`${paths.aur}: needs package()`);
  }
  return errors;
}

async function main(argv) {
  const { version, dist, out } = readArgs(argv, ["version", "dist", "out"]);
  checkVersion(version);
  const sums = parseSums(readFileSync(join(dist, "SHA256SUMS"), "utf8"));
  const files = new Map();
  for (const path of Object.values(manifestPaths(version))) {
    try {
      files.set(path, readFileSync(join(out, path), "utf8"));
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
  }
  const errors = checkManifests(version, sums, files);
  if (errors.length > 0) fail(errors.join("\n"));
  console.log(`${files.size} manifests of version ${version} are valid and match SHA256SUMS`);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await runCli(main);
