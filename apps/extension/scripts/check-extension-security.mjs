// Static security gate for the browser extension (Phase 3 design §9.3, rules R-1..R-14).
// Fails CI if the extension's attack surface, supply chain or release artifacts are widened.
//
//   node scripts/check-extension-security.mjs      # run from apps/extension AFTER build:all + zip:all
//
// `checkAll(inputs)` is pure so scripts/check-extension-security.test.mjs can feed negative
// fixtures for every rule. Each error string starts with its rule id ("R-7: ...").
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, posix, relative } from "node:path";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";
import { listZipEntries, readZipEntry } from "./zip-read.mjs";

/** Exact CSP for all extension pages (design §4.4). */
export const EXPECTED_CSP =
  "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; " +
  "font-src 'self'; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

export const REQUIRED_PERMISSIONS = [
  "activeTab",
  "alarms",
  "contextMenus",
  "downloads",
  "nativeMessaging",
  "scripting",
  "storage",
  // It has no install warning, and sees no request until the person allows the access to sites.
  "webRequest",
];
export const OPTIONAL_PERMISSIONS = ["cookies"];
export const OPTIONAL_HOST_PERMISSIONS = ["<all_urls>"];
export const GECKO_ID = "downdeck@mfayize.github.io";

export const ZIP_BUDGET_BYTES = 250 * 1024;
export const POPUP_JS_GZIP_BUDGET_BYTES = 40 * 1024;
/** The icons come from Feather, whose licence must go with them. */
const ICON_LICENCE = "licenses/Feather-MIT.txt";
export const EXPECTED_ZIPS = ["dist-chrome.zip", "dist-firefox.zip"];

/** The complete set of top-level npm packages (adding one is a deliberate, reviewed gate edit). */
export const ALLOWED_TOP_LEVEL_DEPS = [
  "@eslint/js",
  "@playwright/test",
  "@sveltejs/vite-plugin-svelte",
  "@testing-library/svelte",
  "@webext-core/fake-browser",
  "@wxt-dev/module-svelte",
  "eslint",
  "eslint-plugin-svelte",
  "globals",
  "jsdom",
  "svelte",
  "svelte-check",
  "typescript",
  "typescript-eslint",
  "vite",
  "vitest",
  "web-ext",
  "wxt",
];
export const BANNED_TOP_LEVEL_DEPS = ["@types/chrome", "webextension-polyfill", "plasmo", "@crxjs/vite-plugin"];
/** Registry packages that may carry an install script (optional macOS file watcher only). */
export const ALLOWED_INSTALL_SCRIPT_PACKAGES = ["node_modules/fsevents"];
/** URL prefixes permitted as literals in extension sources (XML namespaces are not network access). */
export const REMOTE_LITERAL_ALLOWLIST = ["http://www.w3.org/"];

const SECRET_KEY_RE = /cookie|authorization|token|secret/i;

const FORBIDDEN_CODE = [
  [/\beval\s*\(/, "eval("],
  [/\bnew\s+Function\b/, "new Function"],
  [/\.(?:innerHTML|outerHTML)\b/, "innerHTML/outerHTML"],
  [/\binsertAdjacentHTML\b/, "insertAdjacentHTML"],
  [/\bdocument\.write(?:ln)?\s*\(/, "document.write"],
  [/\{@html\b/, "{@html}"],
  [/\bimportScripts\b/, "importScripts"],
  [/\bonMessageExternal\b/, "onMessageExternal"],
  [/\bfetch\s*\(/, "fetch("],
  [/\bXMLHttpRequest\b/, "XMLHttpRequest"],
  [/\bWebSocket\b/, "WebSocket"],
  [/\bEventSource\b/, "EventSource"],
  [/\bsendBeacon\b/, "sendBeacon"],
];

const sorted = (a) => [...a].sort();
const same = (a, b) => JSON.stringify(sorted(a)) === JSON.stringify(sorted(b));

/** Derives the Chromium extension ID from a base64 DER SubjectPublicKeyInfo. */
export function deriveExtensionId(publicKeyB64) {
  const der = Buffer.from(publicKeyB64.trim(), "base64");
  const hex = createHash("sha256").update(der).digest("hex").slice(0, 32);
  return [...hex].map((c) => String.fromCharCode("a".charCodeAt(0) + Number.parseInt(c, 16))).join("");
}

/** Extracts the string literals of `pub const NAME: &[&str] = &[...]` (any cfg attribute allowed). */
export function parseIdsRs(text, name) {
  const m = new RegExp(`${name}\\s*:\\s*&\\[&str\\]\\s*=\\s*&\\[([^\\]]*)\\]`).exec(text);
  if (!m) return null;
  return [...m[1].matchAll(/"([^"]*)"/g)].map((x) => x[1]);
}

/** Removes comments (best effort) so greps do not trip over documentation. */
export function stripComments(path, text) {
  let t = text.replace(/\/\*[\s\S]*?\*\//g, "");
  if (/\.(svelte|html)$/.test(path)) t = t.replace(/<!--[\s\S]*?-->/g, "");
  return t.replace(/(^|[^:"'`\w])\/\/.*$/gm, "$1");
}

/** Returns the argument text of each `.set(` call on a `storage.{local,sync,session,managed}` area. */
function storageSetArguments(code) {
  const out = [];
  const re = /\bstorage\s*\.\s*(?:local|sync|session|managed)\s*\.\s*set\s*\(/g;
  while (re.exec(code)) {
    let depth = 1;
    let i = re.lastIndex;
    while (i < code.length && depth > 0) {
      const c = code[i++];
      if (c === "(") depth++;
      else if (c === ")") depth--;
    }
    out.push(code.slice(re.lastIndex, i - 1));
  }
  return out;
}

/** The only icons the manifest may declare. */
export const ICONS = { 16: "icon-16.png", 32: "icon-32.png", 48: "icon-48.png", 128: "icon-128.png" };

function checkManifestCommon(label, m, errors) {
  for (const [key, icons] of [
    ["icons", m.icons],
    ["action.default_icon", m.action?.default_icon],
  ]) {
    if (JSON.stringify(icons) !== JSON.stringify(ICONS)) errors.push(`R-1: ${label}: ${key} must be the local 16, 32, 48 and 128 px icons`);
  }
  // R-1
  if (m.manifest_version !== 3) errors.push(`R-1: ${label}: manifest_version must be 3 (got ${JSON.stringify(m.manifest_version)})`);
  // R-2
  const perms = m.permissions ?? [];
  if (!same(perms, REQUIRED_PERMISSIONS))
    errors.push(`R-2: ${label}: permissions must be exactly [${sorted(REQUIRED_PERMISSIONS)}] (got [${sorted(perms)}])`);
  if (!same(m.optional_permissions ?? [], OPTIONAL_PERMISSIONS))
    errors.push(`R-2: ${label}: optional_permissions must be exactly [${OPTIONAL_PERMISSIONS}]`);
  if (!same(m.optional_host_permissions ?? [], OPTIONAL_HOST_PERMISSIONS))
    errors.push(`R-2: ${label}: optional_host_permissions must be exactly [${OPTIONAL_HOST_PERMISSIONS}]`);
  if ((m.permissions ?? []).some((p) => p === "<all_urls>" || /^(\*|https?|ftp|file):\/\//.test(p)))
    errors.push(`R-2: ${label}: host patterns / <all_urls> are only allowed under optional_host_permissions`);
  // R-3
  for (const k of ["content_scripts", "externally_connectable", "web_accessible_resources"]) {
    if (k in m) errors.push(`R-3: ${label}: "${k}" is forbidden`);
  }
  if ((m.host_permissions ?? []).length > 0) errors.push(`R-3: ${label}: required host_permissions are forbidden`);
  // R-4
  const csp = m.content_security_policy?.extension_pages;
  if (csp !== EXPECTED_CSP) errors.push(`R-4: ${label}: extension_pages CSP must equal the §4.4 string exactly (got ${JSON.stringify(csp)})`);
  if (typeof csp === "string") {
    if (/unsafe-eval|wasm-unsafe-eval/.test(csp)) errors.push(`R-4: ${label}: CSP must not allow eval / wasm-unsafe-eval`);
    for (const dir of csp.split(";").map((d) => d.trim()).filter(Boolean)) {
      const [name, ...vals] = dir.split(/\s+/);
      if (vals.includes("'unsafe-inline'") && name !== "style-src-attr")
        errors.push(`R-4: ${label}: 'unsafe-inline' only allowed in style-src-attr (found in ${name})`);
      if (name === "script-src" && vals.some((v) => /^(data|blob|filesystem):$/.test(v)))
        errors.push(`R-4: ${label}: script-src must not allow data:/blob:`);
      if (vals.some((v) => v === "*" || /^(https?|wss?):/.test(v)))
        errors.push(`R-4: ${label}: CSP must not contain remote origins or wildcards (${name})`);
    }
  }
  // R-5
  if (m.incognito !== "not_allowed") errors.push(`R-5: ${label}: incognito must be "not_allowed"`);
}

function checkFirefox(label, m, errors) {
  // R-11
  const gecko = m.browser_specific_settings?.gecko;
  if (gecko?.id !== GECKO_ID) errors.push(`R-11: ${label}: gecko.id must be ${GECKO_ID}`);
  const required = gecko?.data_collection_permissions?.required;
  if (!Array.isArray(required) || required.length !== 1 || required[0] !== "none")
    errors.push(`R-11: ${label}: data_collection_permissions.required must be ["none"]`);
  if (gecko?.strict_min_version !== "140.0") errors.push(`R-11: ${label}: gecko.strict_min_version must be "140.0"`);
  // data_collection_permissions needs Firefox for Android >= 142 (web-ext lint KEY_FIREFOX_ANDROID_UNSUPPORTED_BY_MIN_VERSION)
  if (m.browser_specific_settings?.gecko_android?.strict_min_version !== "142.0")
    errors.push(`R-11: ${label}: gecko_android.strict_min_version must be "142.0"`);
  // R-14
  if ("minimum_chrome_version" in m) errors.push(`R-14: ${label}: Firefox manifest must not contain minimum_chrome_version`);
}

function checkChromium(label, m, errors) {
  // R-14 (positive half): Chromium keeps the floor
  if (m.minimum_chrome_version !== "120") errors.push(`R-14: ${label}: Chromium manifest must set minimum_chrome_version "120"`);
  if ("browser_specific_settings" in m) errors.push(`R-14: ${label}: Chromium manifest must not carry browser_specific_settings`);
}

/** Pure gate. Returns an array of error strings (empty = pass). */
export function checkAll(inputs) {
  const errors = [];
  const { manifests = [], zips = [], sources = {}, pkg = {}, lock = {}, devPublicKey = "", manualPublicKey = "", idsRs = "" } = inputs;

  if (manifests.length === 0) errors.push("R-1: no built manifests found (run npm run build:all first)");
  const hasBrowser = (b) => manifests.some((x) => x.browser === b && !x.dev);
  for (const b of ["chrome", "firefox"]) {
    if (!hasBrowser(b)) errors.push(`R-1: missing production build for ${b}`);
  }

  // ---- manifests (production + development outputs) -----------------------------------------
  for (const { dir, browser, dev, manual, manifest } of manifests) {
    checkManifestCommon(dir, manifest, errors);
    if (browser === "firefox") checkFirefox(dir, manifest, errors);
    else checkChromium(dir, manifest, errors);
    if (!dev && "key" in manifest) errors.push(`R-13: ${dir}: production manifest must not contain "key"`);
    if (manual) {
      // Carried by the desktop application. It must be the production build with the manual key.
      const { key, ...rest } = manifest;
      const production = manifests.find((x) => x.browser === browser && !x.dev)?.manifest;
      if (key !== manualPublicKey.trim()) errors.push(`R-8: ${dir}: manifest key must equal manual/manual-public-key.txt`);
      if (JSON.stringify(rest) !== JSON.stringify(production)) errors.push(`R-8: ${dir}: must be the production manifest apart from "key"`);
    } else if (dev && browser === "chrome" && manifest.key !== devPublicKey.trim())
      errors.push(`R-8: ${dir}: development manifest key must equal dev/dev-public-key.txt`);
  }

  // ---- zips (R-13 runs on the actual release artifacts) -------------------------------------
  for (const name of EXPECTED_ZIPS) {
    const z = zips.find((x) => x.name === name);
    if (!z) {
      errors.push(`R-13: ${name} not found (run npm run zip:all before the security gate)`);
      continue;
    }
    if (!z.manifest) {
      errors.push(`R-13: ${name}: manifest.json missing from zip`);
      continue;
    }
    if ("key" in z.manifest) errors.push(`R-13: ${name}: store zip manifest must not contain "key"`);
    if ((z.entries ?? []).some((e) => /(dev|manual)-public-key|\.pem$/i.test(e)))
      errors.push(`R-13: ${name}: zip must not contain key material`);
    for (const icon of Object.values(ICONS)) {
      if (!(z.entries ?? []).includes(icon)) errors.push(`R-13: ${name}: declared icon ${icon} is missing from the zip`);
    }
    if (!(z.entries ?? []).includes(ICON_LICENCE)) errors.push(`R-13: ${name}: ${ICON_LICENCE} is missing from the zip`);
    checkManifestCommon(name, z.manifest, errors);
    if (name.includes("firefox")) checkFirefox(name, z.manifest, errors);
    else checkChromium(name, z.manifest, errors);
    // R-10
    if (z.size > ZIP_BUDGET_BYTES) errors.push(`R-10: ${name} is ${z.size} B, over the ${ZIP_BUDGET_BYTES} B budget`);
  }
  const popup = inputs.popupJsGzipBytes;
  if (typeof popup !== "number") errors.push("R-10: popup JS size not measured");
  else if (popup > POPUP_JS_GZIP_BUDGET_BYTES)
    errors.push(`R-10: popup JS is ${popup} B gzip, over the ${POPUP_JS_GZIP_BUDGET_BYTES} B budget`);

  // ---- sources (R-6, R-7, R-12) ----------------------------------------------------------------
  for (const [path, raw] of Object.entries(sources)) {
    if (/\.test\.[cm]?[jt]s$/.test(path) || path.endsWith(".d.ts")) continue;
    const code = stripComments(path, raw);
    for (const [re, label] of FORBIDDEN_CODE) {
      if (re.test(code)) errors.push(`R-6: ${path}: forbidden construct ${label}`);
    }
    for (const m of raw.matchAll(/https?:\/\/[^\s"'`)<>]*/g)) {
      if (!REMOTE_LITERAL_ALLOWLIST.some((p) => m[0].startsWith(p)))
        errors.push(`R-6: ${path}: remote URL literal ${m[0]}`);
    }
    if (/(?<!\bport\.)\b(?:runtime\.)?(?:onMessage|onConnect)\s*\.\s*addListener\b/.test(code) && !/\bsender\??\.id\b/.test(code))
      errors.push(`R-7: ${path}: runtime.onMessage/onConnect handler must verify sender.id`);
    for (const arg of storageSetArguments(code)) {
      if (SECRET_KEY_RE.test(arg)) errors.push(`R-12: ${path}: storage write references a secret-like key`);
    }
  }

  // ---- ID parity (R-8) ---------------------------------------------------------------------------
  const devIds = parseIdsRs(idsRs, "DEV_EXTENSION_IDS");
  const prodIds = parseIdsRs(idsRs, "PRODUCTION_CHROMIUM_IDS");
  if (!devPublicKey.trim()) errors.push("R-8: dev/dev-public-key.txt is empty");
  if (devIds === null) errors.push("R-8: DEV_EXTENSION_IDS not found in ids.rs");
  else if (devPublicKey.trim() && !devIds.includes(deriveExtensionId(devPublicKey)))
    errors.push(`R-8: ID derived from dev public key (${deriveExtensionId(devPublicKey)}) is not in DEV_EXTENSION_IDS`);
  if (devIds && devIds.some((id) => !/^[a-p]{32}$/.test(id))) errors.push("R-8: malformed DEV_EXTENSION_IDS entry");
  if (prodIds === null) errors.push("R-8: PRODUCTION_CHROMIUM_IDS not found in ids.rs");
  else if (prodIds.some((id) => !/^[a-p]{32}$/.test(id))) errors.push("R-8: PRODUCTION_CHROMIUM_IDS entry is not 32 chars of [a-p]");
  if (devIds && prodIds && devIds.some((d) => prodIds.includes(d))) errors.push("R-8: a dev ID must never be listed as production");
  const manualIds = parseIdsRs(idsRs, "MANUAL_EXTENSION_IDS");
  if (!manualPublicKey.trim()) errors.push("R-8: manual/manual-public-key.txt is empty");
  else if (JSON.stringify(manualIds) !== JSON.stringify([deriveExtensionId(manualPublicKey)]))
    errors.push("R-8: MANUAL_EXTENSION_IDS must be exactly the ID derived from the manual public key");
  if (manualIds?.some((id) => devIds?.includes(id) || prodIds?.includes(id))) errors.push("R-8: the manual ID must differ from all other IDs");

  // ---- supply chain (R-9) ------------------------------------------------------------------------
  const scripts = pkg.scripts ?? {};
  for (const k of ["install", "preinstall", "postinstall"]) {
    if (k in scripts) errors.push(`R-9: package.json scripts.${k} is forbidden`);
  }
  const top = { ...(pkg.dependencies ?? {}), ...(pkg.devDependencies ?? {}), ...(pkg.optionalDependencies ?? {}) };
  for (const [name, range] of Object.entries(top)) {
    if (BANNED_TOP_LEVEL_DEPS.includes(name)) errors.push(`R-9: banned dependency ${name}`);
    else if (!ALLOWED_TOP_LEVEL_DEPS.includes(name)) errors.push(`R-9: dependency ${name} is not on the allow-list`);
    if (!/^\d+\.\d+\.\d+$/.test(range) && !(name === "typescript" && range === "~6.0.3"))
      errors.push(`R-9: ${name}@${range} must be an exact pin`);
  }
  for (const [path, entry] of Object.entries(lock.packages ?? {})) {
    if (!path) continue;
    const resolved = entry.resolved;
    if (entry.link || (resolved && !resolved.startsWith("https://registry.npmjs.org/")))
      errors.push(`R-9: lockfile entry ${path} is not an npm registry https resolution (${resolved ?? "link"})`);
    if (entry.hasInstallScript && !ALLOWED_INSTALL_SCRIPT_PACKAGES.includes(path))
      errors.push(`R-9: lockfile entry ${path} has an install script`);
  }
  if (lock.lockfileVersion !== 3) errors.push("R-9: package-lock.json must be lockfileVersion 3");

  return errors;
}

// ---------------------------------------------------------------------------------------------
// Loader (CLI only)
// ---------------------------------------------------------------------------------------------

/** gzip size of the JS a popup page loads (script tags, modulepreloads and static imports). */
export function popupJsGzipBytes(outDir) {
  const html = readFileSync(join(outDir, "popup.html"), "utf8");
  const seen = new Set();
  const queue = [...html.matchAll(/(?:src|href)="(\/[^"]+\.js)"/g)].map((m) => m[1].slice(1));
  let total = 0;
  while (queue.length) {
    const rel = queue.pop();
    if (seen.has(rel)) continue;
    seen.add(rel);
    const buf = readFileSync(join(outDir, rel));
    total += gzipSync(buf).length;
    const text = buf.toString("utf8");
    for (const m of text.matchAll(/(?:from|import)\s*["'](\.{1,2}\/[^"']+\.js)["']/g)) {
      queue.push(posix.normalize(posix.join(dirname(rel).replaceAll("\\", "/"), m[1])));
    }
  }
  return total;
}

/** Reads the repo files (cwd = apps/extension). */
export function loadInputs(root = ".") {
  const out = join(root, ".output");
  const manifests = [];
  if (existsSync(out)) {
    for (const d of readdirSync(out, { withFileTypes: true })) {
      const m = /^(chrome|firefox|edge|safari)-mv\d+(-(.+))?$/.exec(d.name);
      if (!d.isDirectory() || !m) continue;
      const file = join(out, d.name, "manifest.json");
      if (existsSync(file)) {
        manifests.push({ dir: d.name, browser: m[1], dev: Boolean(m[3]), manual: m[3] === "manual", manifest: JSON.parse(readFileSync(file, "utf8")) });
      }
    }
  }
  const zips = [];
  for (const name of EXPECTED_ZIPS) {
    const file = join(out, name);
    if (!existsSync(file)) continue;
    const buf = readFileSync(file);
    const raw = readZipEntry(buf, "manifest.json");
    zips.push({
      name,
      size: statSync(file).size,
      entries: listZipEntries(buf).map((e) => e.name),
      manifest: raw ? JSON.parse(raw.toString("utf8")) : null,
    });
  }
  const sources = {};
  for (const dir of ["entrypoints", "src"]) {
    for (const [path, text] of Object.entries(walkRel(join(root, dir), root, [".ts", ".js", ".svelte", ".html", ".css"]))) {
      sources[path] = text;
    }
  }
  const chromeDir = join(out, "chrome-mv3");
  return {
    manifests,
    zips,
    sources,
    pkg: JSON.parse(readFileSync(join(root, "package.json"), "utf8")),
    lock: JSON.parse(readFileSync(join(root, "package-lock.json"), "utf8")),
    devPublicKey: readFileSync(join(root, "dev", "dev-public-key.txt"), "utf8"),
    manualPublicKey: readFileSync(join(root, "manual", "manual-public-key.txt"), "utf8"),
    idsRs: readFileSync(join(root, "..", "..", "crates", "dm-native-host", "src", "ids.rs"), "utf8"),
    popupJsGzipBytes: existsSync(join(chromeDir, "popup.html")) ? popupJsGzipBytes(chromeDir) : undefined,
  };
}

function walkRel(dir, root, exts) {
  const out = {};
  if (!existsSync(dir)) return out;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) Object.assign(out, walkRel(p, root, exts));
    else if (exts.some((x) => e.name.endsWith(x))) out[relative(root, p).replaceAll("\\", "/")] = readFileSync(p, "utf8");
  }
  return out;
}

const invokedDirectly = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (invokedDirectly) {
  const errors = checkAll(loadInputs());
  if (errors.length) {
    console.error("Extension security assertions FAILED:\n - " + errors.join("\n - "));
    process.exit(1);
  }
  console.log(
    "Extension security assertions PASSED (R-1..R-14: MV3, permissions, CSP, incognito, source greps, sender checks, ID parity, supply chain, budgets, Firefox settings, storage writes, zip key absence, Firefox no minimum_chrome_version).",
  );
}
