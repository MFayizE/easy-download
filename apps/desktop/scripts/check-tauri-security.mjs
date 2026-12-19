// Static Tauri security assertions (Phase 2 spec: tauri-desktop-shell / desktop-release-and-slos).
// Fails CI if the WebView attack surface is widened. Run from apps/desktop.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const tauriDir = "src-tauri";
const errors = [];
const fail = (m) => errors.push(m);
const readJson = (p) => JSON.parse(readFileSync(p, "utf8"));

// --- tauri.conf.json -------------------------------------------------------
const conf = readJson(join(tauriDir, "tauri.conf.json"));
const sec = conf.app?.security ?? {};
if (conf.app?.withGlobalTauri !== false) fail("app.withGlobalTauri must be false");
if (sec.freezePrototype !== true) fail("app.security.freezePrototype must be true");
for (const k of ["dangerousDisableAssetCspModification", "dangerousRemoteDomainIpcAccess", "assetProtocol"]) {
  if (sec[k] !== undefined && sec[k] !== false) fail(`app.security.${k} must be absent/false`);
}
const csp = typeof sec.csp === "string" ? sec.csp : null;
if (!csp) {
  fail("app.security.csp must be a string");
} else {
  const d = {};
  for (const part of csp.split(";").map((s) => s.trim()).filter(Boolean)) {
    const [name, ...vals] = part.split(/\s+/);
    d[name] = vals;
  }
  if (JSON.stringify(d["default-src"]) !== JSON.stringify(["'none'"])) fail("CSP default-src must be 'none'");
  for (const [name, vals] of Object.entries(d)) {
    for (const v of vals) {
      if (v === "'unsafe-eval'" || v === "'wasm-unsafe-eval'") fail(`CSP ${name} contains ${v}`);
      if (v === "'unsafe-inline'" && name !== "style-src-attr") fail(`CSP 'unsafe-inline' only allowed in style-src-attr (found in ${name})`);
      if ((v === "data:" || v === "blob:") && (name === "script-src" || name === "script-src-elem" || name === "default-src"))
        fail(`CSP ${name} contains ${v} (CVE-2026-95626)`);
      if (v === "*" || /^https?:\/\/(?!ipc\.localhost$)/.test(v) || /^wss?:/.test(v))
        fail(`CSP ${name} allows remote origin ${v}`);
    }
  }
  if (!d["script-src"] || d["script-src"].join(" ") !== "'self'") fail("CSP script-src must be exactly 'self'");
  if (!d["style-src-attr"]?.includes("'unsafe-inline'")) fail("CSP style-src-attr must allow 'unsafe-inline' (virtualizer transforms)");
  for (const n of ["style-src", "style-src-elem"]) if (d[n]?.join(" ") !== "'self'") fail(`CSP ${n} must be exactly 'self'`);
}
if (JSON.stringify(conf.bundle?.externalBin) !== JSON.stringify(["binaries/ezdl-daemon"]))
  fail('bundle.externalBin must be ["binaries/ezdl-daemon"]');

// --- capabilities ------------------------------------------------------------
const BANNED_PERM = ["http:", "fs:", "shell:", "dialog:", "opener:", "notification:", "updater:", "process:", "global-shortcut:"];
const capDir = join(tauriDir, "capabilities");
for (const f of existsSync(capDir) ? readdirSync(capDir) : []) {
  if (!f.endsWith(".json")) continue;
  const cap = readJson(join(capDir, f));
  for (const p of cap.permissions ?? []) {
    const id = typeof p === "string" ? p : p.identifier;
    if (BANNED_PERM.some((b) => id.startsWith(b))) fail(`capabilities/${f}: banned permission ${id}`);
  }
  if (cap.remote) fail(`capabilities/${f}: remote capability not allowed`);
}

// --- npm: zero @tauri-apps/plugin-* -------------------------------------------
const pkg = readJson("package.json");
for (const sect of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
  for (const name of Object.keys(pkg[sect] ?? {})) {
    if (name.startsWith("@tauri-apps/plugin-")) fail(`package.json ${sect}: ${name} (plugins are Rust-side only)`);
  }
}

// --- Cargo.lock / sources: banned crates --------------------------------------
const lock = readFileSync(join(tauriDir, "Cargo.lock"), "utf8");
const crates = new Set([...lock.matchAll(/^name = "([^"]+)"/gm)].map((m) => m[1]));
// NOTE: `reqwest` legitimately appears in Cargo.lock because tauri 2.13.1 declares it under
// `cfg(any(target_os = "android", all(target_vendor = "apple", not(target_os = "macos"))))` (mobile
// only). It is never compiled for a Tier-1 desktop target. The banned-crate guarantee for
// ring/reqwest/openssl/openssl-sys/native-tls is therefore enforced per Tier-1 target by
// `cargo tree --target <t> -i <crate>` + `cargo deny` (see ci.yml `desktop-supply-chain`), not by
// grepping the lockfile. Plugin crates that must never be shipped are still asserted here.
for (const c of ["tauri-plugin-http", "tauri-plugin-updater", "tauri-plugin-shell", "ring", "openssl", "openssl-sys", "native-tls"]) {
  if (crates.has(c)) fail(`Cargo.lock contains banned crate ${c}`);
}
const walkRs = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? walkRs(join(dir, e.name)) : e.name.endsWith(".rs") ? [join(dir, e.name)] : [],
  );
for (const f of walkRs(join(tauriDir, "src"))) {
  const src = readFileSync(f, "utf8");
  if (/tauri_plugin_(http|updater|shell|fs)\b/.test(src)) fail(`${f}: forbidden plugin registered`);
}

if (errors.length) {
  console.error("Tauri security assertions FAILED:\n - " + errors.join("\n - "));
  process.exit(1);
}
console.log("Tauri security assertions PASSED (CSP, capabilities, npm plugins, banned crates).");
