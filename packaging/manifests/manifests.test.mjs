// node --test packaging/manifests/manifests.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { manifestPaths, parseSums, selectArtifacts } from "./common.mjs";
import { buildManifests } from "./generate.mjs";
import { sampleHash, sampleNames, sampleSums, writeSampleDist } from "./sample-dist.mjs";
import { checkSchema } from "./schema.mjs";
import { checkManifests, parseYaml } from "./validate.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const VERSION = "1.4.2";

const names = sampleNames;
const hash = sampleHash;
const sumsText = sampleSums;
const sums = (version = VERSION) => parseSums(sumsText(names(version)));

const run = (script, version, dir) =>
  spawnSync(
    process.execPath,
    [join(HERE, script), "--version", version, "--dist", dir, "--out", join(dir, "out")],
    { encoding: "utf8" },
  );

test("generated files are valid for release and pre-release versions", () => {
  for (const version of [VERSION, "0.1.0", "2.0.0-rc.1"]) {
    const files = buildManifests(version, sums(version));
    assert.equal(files.size, 6);
    assert.deepEqual(checkManifests(version, sums(version), files), []);
  }
});

test("every hash and URL comes from SHA256SUMS", () => {
  const artifacts = Object.values(selectArtifacts(VERSION, sums()));
  assert.equal(artifacts.length, 8);
  const text = [...buildManifests(VERSION, sums()).values()].join("\n").toLowerCase();
  for (const { file, sha256 } of artifacts) {
    assert.equal(sha256, hash(file));
    assert.ok(text.includes(sha256), file);
  }
  const known = new Set(artifacts.map((a) => a.sha256));
  const used = text.match(/\b[0-9a-f]{64}\b/g);
  assert.equal(used.length, 8);
  assert.ok(used.every((h) => known.has(h)));
});

test("a wrong hash in any file is found", () => {
  const good = buildManifests(VERSION, sums());
  let changed = 0;
  for (const [path, text] of good) {
    for (const match of text.matchAll(/\b[0-9a-fA-F]{64}\b/g)) {
      const digit = match[0][0] === "0" ? "1" : "0";
      const bad = text.slice(0, match.index) + digit + text.slice(match.index + 1);
      const errors = checkManifests(VERSION, sums(), new Map([...good, [path, bad]]));
      assert.ok(errors.some((e) => e.includes("hash")), path);
      changed += 1;
    }
  }
  assert.equal(changed, 8);
});

test("a missing or doubled artifact is named", () => {
  for (const [name, use] of [
    [`EASY-DOWNLOAD_${VERSION}_arm64-setup.exe`, "winget arm64"],
    ["easy-download-portable-windows-aarch64.zip", "scoop arm64"],
    [`EASY-DOWNLOAD_${VERSION}_x64.dmg`, "homebrew intel"],
    [`EASY-DOWNLOAD_${VERSION}_arm64.deb`, "aur aarch64"],
  ]) {
    const rest = names(VERSION).filter((n) => n !== name);
    assert.throws(() => buildManifests(VERSION, parseSums(sumsText(rest))), new RegExp(`no artifact for ${use}`));
  }
  const two = parseSums(sumsText([...names(VERSION), "EASY-DOWNLOAD_1.4.1_x64.dmg"]));
  assert.throws(() => buildManifests(VERSION, two), /more than one artifact for homebrew intel/);
});

test("artifacts built as another version are refused", () => {
  assert.throws(() => buildManifests("1.4.3", sums()), /built as version 1\.4\.2, not 1\.4\.3/);
});

test("hostile version text is refused", () => {
  for (const version of [
    "", "1.2", "v1.2.3", "1.2.3\n", "1.2.3\nInjected: yes", "1.2.3-", "1.2.3-a b", '1.2.3-"', "1.2.3-'",
    "1.2.3-$(id)", "1.2.3-`id`", "1.2.3;id", "1.2.3-a/../b", "1.2.3-#{x}", "１.2.3", "1.2.3+build",
    `1.2.3-${"a".repeat(80)}`, undefined, 1.2,
  ]) {
    assert.throws(() => buildManifests(version, sums()), /refused version/, String(version));
  }
});

test("a malformed SHA256SUMS is refused", () => {
  const h = "a".repeat(64);
  for (const text of [`${h} x\n`, `${h}  a b\n`, `${h}  ../a\n`, `${h}  a'b\n`, `${"a".repeat(63)}  a\n`, "x\n"]) {
    assert.throws(() => parseSums(text), /unreadable SHA256SUMS line/);
  }
  assert.throws(() => parseSums(`${h}  a\n${h}  a\n`), /twice/);
});

test("a file without a required field, or with broken syntax, is found", () => {
  const good = buildManifests(VERSION, sums());
  const paths = manifestPaths(VERSION);
  const problems = (path, change) => {
    const text = change(good.get(path));
    assert.notEqual(text, good.get(path), `${path} was not changed`);
    return checkManifests(VERSION, sums(), new Map([...good, [path, text]]));
  };
  const drop = (pattern) => (text) => text.replace(pattern, "");
  for (const [path, change, expected] of [
    [paths.wingetLocale, drop(/^License: .*\n/m), "lacks License"],
    [paths.wingetInstaller, drop(/^ {2}InstallerSha256: .*\n/m), "lacks InstallerSha256"],
    [paths.wingetInstaller, (t) => t.replace('"nullsoft"', '"setup"'), "must be one of"],
    [paths.wingetVersion, (t) => `${t}Extra: "1"\n`, "unknown field Extra"],
    [paths.wingetVersion, (t) => t.replace('"en-US"', '"en-US'), "YAML syntax"],
    [paths.scoop, drop(/^ {4}"homepage": .*\n/m), "lacks homepage"],
    [paths.scoop, (t) => t.replace("{", ""), "JSON"],
    [paths.homebrew, drop(/^ {2}app .*\n/m), "exactly one app"],
    [paths.homebrew, drop(/^end\n/m), "cask block"],
    [paths.aur, drop(/^pkgrel=.*\n/m), "exactly one pkgrel"],
    [paths.aur, drop(/^package\(\)[^]*$/m), "needs package()"],
  ]) {
    const errors = problems(path, change);
    assert.ok(errors.some((e) => e.includes(expected)), `${path}: ${expected}: ${errors}`);
  }
  const without = new Map(good);
  without.delete(paths.aur);
  assert.ok(checkManifests(VERSION, sums(), without).some((e) => e.includes("is missing")));
});

test("the schema checker refuses keywords that it does not know", () => {
  assert.throws(() => checkSchema({ contains: {} }, []), /unsupported schema keyword/);
  assert.deepEqual(checkSchema({ type: "string", maxLength: 1 }, "ab"), ["$: is longer than 1"]);
  assert.equal(checkSchema({ additionalProperties: false, properties: { a: true } }, { b: 1 }).length, 1);
});

test("the YAML reader accepts only what the generator writes", () => {
  assert.deepEqual(parseYaml('A: "1"\nB:\n- C: "2"\n  D: "3"\n- C: "4"\nE:\n- "5"\n'), {
    A: "1", B: [{ C: "2", D: "3" }, { C: "4" }], E: ["5"],
  });
  for (const text of ["", "A: 1\n", 'A: "1"\nA: "2"\n', 'A: "1"\n  B: "2"\n', "A:\n", '- "1"\n']) {
    assert.throws(() => parseYaml(text), /YAML syntax/, JSON.stringify(text));
  }
});

test("the command line works on a dist folder and stops at a file that does not match", () => {
  const dir = mkdtempSync(join(tmpdir(), "ezdl-manifests-"));
  writeSampleDist(dir, names(VERSION));
  try {
    const made = run("generate.mjs", VERSION, dir);
    assert.equal(made.status, 0, made.stderr);
    assert.equal(run("validate.mjs", VERSION, dir).status, 0);

    const hostile = run("generate.mjs", "1.4.2$(id)", dir);
    assert.equal(hostile.status, 1);
    assert.match(hostile.stderr, /refused version/);

    writeFileSync(join(dir, `EASY-DOWNLOAD_${VERSION}_x64.dmg`), "changed after hashing");
    const changed = run("generate.mjs", VERSION, dir);
    assert.equal(changed.status, 1);
    assert.match(changed.stderr, /_x64\.dmg \(homebrew intel\) has SHA-256/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("release.yml only attaches the manifests to the run", () => {
  const text = readFileSync(join(HERE, "../../.github/workflows/release.yml"), "utf8").replaceAll("\r\n", "\n");
  const job = /^ {2}package-manifests:\n((?: {4}.*\n|\n)+)/m.exec(text)?.[1];
  assert.ok(job, "job package-manifests not found");
  assert.match(job, /permissions:\n {6}contents: read\n {4}steps:/);
  assert.doesNotMatch(job, /secrets\.|GITHUB_TOKEN|GH_TOKEN|: write|gh |git push|curl|wingetcreate|komac/);
  assert.match(job, /actions\/upload-artifact@/);
  // The whole workflow knows no credential of a package manager.
  const secrets = new Set([...text.matchAll(/secrets\.([A-Z0-9_]+)/g)].map((m) => m[1]));
  assert.deepEqual([...secrets].sort(), SECRETS);
  assert.doesNotMatch(text, /winget-pkgs|wingetcreate|komac|aur\.archlinux\.org|homebrew-tap\.git|scoop-bucket/i);
});

const SECRETS = ["GITHUB_TOKEN", "MINISIGN_PASSWORD", "MINISIGN_SECRET_KEY"];

test("the published schemas are complete", () => {
  assert.equal(readdirSync(join(HERE, "schemas")).filter((n) => n.endsWith(".json")).length, 4);
});
