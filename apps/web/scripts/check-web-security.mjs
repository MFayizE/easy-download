// Static security gate for the remote Web UI (`ADR-029`, `T35`).
//
// `checkAll(inputs)` is a PURE function (no I/O) so that every rule has a negative fixture in
// `check-web-security.test.mjs`; the CLI below only gathers the real tree and calls it.
//
//   W-1  no `@tauri-apps/*` anywhere (manifest, lockfile, sources)
//   W-2  exact-pinned dependency allow-list, no install-script hooks, registry-only lockfile
//   W-3  no localStorage / sessionStorage / indexedDB / document.cookie
//   W-4  no {@html} / innerHTML / outerHTML / insertAdjacentHTML / document.write / eval / new Function
//   W-5  no remote URLs and no `data:` images (sources, index.html, built CSS)
//   W-6  no backdrop-filter / blur() / gradients (sources and built CSS)
//   W-7  size budgets: JS gzip <= 120 KB, CSS gzip <= 20 KB, raw assets <= 400 KB
//   W-8  CSP parity: the Rust `WEB_UI_CSP` equals the locked string; the shell needs no inline code
//   W-9  one same-origin `fetch` site (`src/lib/api.ts`) that sends credentials + X-Downdeck-CSRF
//   W-10 no service worker, a static web app manifest without foreign URLs, and only relative URLs
import { readdirSync, readFileSync, statSync, existsSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

/** The one locked Content-Security-Policy (design P5 / `remote-web-ui` spec). */
export const EXPECTED_CSP =
  "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/** Locked dependency pins (design §7 / Gate 1). */
export const EXPECTED_DEPS = { "@tanstack/svelte-virtual": "3.14.4" };
export const EXPECTED_DEV_DEPS = {
  "@eslint/js": "10.0.1",
  "@sveltejs/vite-plugin-svelte": "7.3.3",
  "@testing-library/svelte": "5.4.2",
  eslint: "10.17.0",
  "eslint-plugin-svelte": "3.24.1",
  globals: "17.15.0",
  jsdom: "29.1.1",
  svelte: "5.61.1",
  "svelte-check": "4.8.1",
  typescript: "~6.0.3",
  "typescript-eslint": "8.76.0",
  vite: "8.4.4",
  vitest: "5.1.2",
};
const LIFECYCLE_HOOKS = ["preinstall", "install", "postinstall", "prepare", "prepublish", "prepack"];
/** macOS-only optional file watcher; never executed under `npm ci --ignore-scripts`. */
const INSTALL_SCRIPT_ALLOWLIST = new Set(["node_modules/fsevents"]);

export const LIMITS = { jsGzip: 120_000, cssGzip: 20_000, rawTotal: 400_000 };

const FORBIDDEN_STORAGE = [
  /\blocalStorage\b/,
  /\bsessionStorage\b/,
  /\bindexedDB\b/,
  /\bdocument\s*\.\s*cookie\b/,
];
const FORBIDDEN_HTML_EVAL = [
  /\{@html\b/,
  /\binnerHTML\b/,
  /\bouterHTML\b/,
  /\binsertAdjacentHTML\b/,
  /\bdocument\s*\.\s*write(ln)?\s*\(/,
  /(^|[^.\w])eval\s*\(/,
  /\bnew\s+Function\b/,
];
const FORBIDDEN_REMOTE = [
  /https?:\/\//i,
  /(^|["'`(\s=])\/\/[a-z0-9-]+\.[a-z]{2,}/i,
  /\bdata:\s*image/i,
  /url\(\s*['"]?\s*data:/i,
  /@import\s+(url\()?['"]?\s*(https?:)?\/\//i,
];
const FORBIDDEN_VISUAL = [
  /backdrop-filter/i,
  /\bblur\s*\(/i,
  /linear-gradient/i,
  /radial-gradient/i,
  /conic-gradient/i,
];

/** A service worker would outlive the session and could answer for the daemon. */
const FORBIDDEN_WORKER = [/\bserviceWorker\b/, /\bregister\s*\(/, /\bServiceWorkerGlobalScope\b/, /\bnavigator\s*\[/];
const WORKER_FILE = /(^|\/)(sw|service-?worker|workbox[^/]*)\.m?js$/i;
const MANIFEST = "manifest.webmanifest";

const fail = (out, rule, message) => out.push({ rule, message });
const isCode = (p) => /\.(ts|svelte|css|html)$/.test(p) && !/\.test\.[tj]s$/.test(p);

/**
 * Removes comments (and only comments) so that prose mentioning a forbidden API does not trip a
 * rule. A small scanner rather than regexes: it understands string literals, so `"https://x"` is
 * code while `// https://x` is not, and a `/*` inside a line comment does not open a block.
 */
export function stripComments(path, text) {
  const lineComments = /\.(ts|svelte)$/.test(path);
  const htmlComments = /\.(svelte|html)$/.test(path);
  let out = "";
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    const two = text.slice(i, i + 2);
    if (htmlComments && text.startsWith("<!--", i)) {
      const end = text.indexOf("-->", i + 4);
      i = end < 0 ? text.length : end + 3;
    } else if (two === "/*") {
      const end = text.indexOf("*/", i + 2);
      i = end < 0 ? text.length : end + 2;
    } else if (lineComments && two === "//" && text[i - 1] !== ":") {
      const end = text.indexOf("\n", i);
      i = end < 0 ? text.length : end;
    } else if (lineComments && (c === '"' || c === "'" || c === "`")) {
      let j = i + 1;
      while (j < text.length && text[j] !== c) j += text[j] === "\\" ? 2 : 1;
      out += text.slice(i, j + 1);
      i = j + 1;
    } else {
      out += c;
      i += 1;
    }
  }
  return out;
}

/**
 * @param {{
 *   pkg: object, lock: object | null,
 *   sources: {path: string, text: string}[],
 *   dist: {path: string, raw: Buffer}[] | null,
 *   rustCsp: string | null,
 * }} inputs
 * @returns {{rule: string, message: string}[]}
 */
export function checkAll({ pkg, lock, sources, dist, rustCsp }) {
  const out = [];
  const code = sources.filter((s) => isCode(s.path)).map((s) => ({ ...s, text: stripComments(s.path, s.text) }));

  // ---- W-1: no Tauri ---------------------------------------------------------------------
  const allDeps = { ...(pkg.dependencies ?? {}), ...(pkg.devDependencies ?? {}) };
  for (const name of Object.keys(allDeps)) {
    if (name.startsWith("@tauri-apps/")) fail(out, "W-1", `package.json depends on ${name}`);
  }
  for (const key of Object.keys(lock?.packages ?? {})) {
    if (key.includes("@tauri-apps/")) fail(out, "W-1", `lockfile contains ${key}`);
  }
  for (const s of code) {
    if (/@tauri-apps\//.test(s.text) || /__TAURI/.test(s.text)) {
      fail(out, "W-1", `${s.path} references Tauri`);
    }
  }

  // ---- W-2: exact pins, no install hooks, registry-only lockfile --------------------------
  const check = (label, actual, expected) => {
    for (const [name, want] of Object.entries(expected)) {
      if (actual?.[name] !== want) {
        fail(out, "W-2", `${label} ${name} must be pinned to "${want}" (found ${JSON.stringify(actual?.[name])})`);
      }
    }
    for (const name of Object.keys(actual ?? {})) {
      if (!(name in expected)) fail(out, "W-2", `${label} ${name} is not in the allow-list`);
    }
  };
  check("dependency", pkg.dependencies, EXPECTED_DEPS);
  check("devDependency", pkg.devDependencies, EXPECTED_DEV_DEPS);
  for (const hook of LIFECYCLE_HOOKS) {
    if (pkg.scripts && hook in pkg.scripts) fail(out, "W-2", `package.json defines the ${hook} script`);
  }
  if (!lock || !lock.packages) {
    fail(out, "W-2", "package-lock.json is missing");
  } else {
    for (const [key, entry] of Object.entries(lock.packages)) {
      if (key === "") continue;
      if (entry.hasInstallScript && !INSTALL_SCRIPT_ALLOWLIST.has(key)) {
        fail(out, "W-2", `${key} has an install script`);
      }
      if (entry.link) continue;
      if (typeof entry.resolved !== "string" || !entry.resolved.startsWith("https://registry.npmjs.org/")) {
        fail(out, "W-2", `${key} is not resolved from registry.npmjs.org`);
      }
      if (typeof entry.integrity !== "string" || !entry.integrity.startsWith("sha")) {
        fail(out, "W-2", `${key} has no integrity hash`);
      }
    }
  }

  // ---- W-3 / W-4 / W-5 / W-6: source scans -------------------------------------------------
  for (const s of code) {
    for (const rx of FORBIDDEN_STORAGE) {
      if (rx.test(s.text)) fail(out, "W-3", `${s.path} uses client-side storage (${rx})`);
    }
    for (const rx of FORBIDDEN_HTML_EVAL) {
      if (rx.test(s.text)) fail(out, "W-4", `${s.path} uses dynamic HTML / code evaluation (${rx})`);
    }
    for (const rx of FORBIDDEN_REMOTE) {
      if (rx.test(s.text)) fail(out, "W-5", `${s.path} references a remote or data: resource (${rx})`);
    }
    for (const rx of FORBIDDEN_VISUAL) {
      if (rx.test(s.text)) fail(out, "W-6", `${s.path} uses a forbidden visual effect (${rx})`);
    }
  }
  for (const f of dist ?? []) {
    const ext = extname(f.path);
    if (ext === ".css") {
      const text = f.raw.toString("utf8");
      for (const rx of FORBIDDEN_VISUAL) {
        if (rx.test(text)) fail(out, "W-6", `built ${f.path} uses a forbidden visual effect (${rx})`);
      }
      for (const rx of FORBIDDEN_REMOTE) {
        if (rx.test(text)) fail(out, "W-5", `built ${f.path} references a remote or data: resource (${rx})`);
      }
    }
    if (ext === ".html") {
      const text = f.raw.toString("utf8");
      for (const rx of FORBIDDEN_REMOTE) {
        if (rx.test(text)) fail(out, "W-5", `built ${f.path} references a remote or data: resource (${rx})`);
      }
    }
  }

  // ---- W-7: budgets ---------------------------------------------------------------------
  if (dist) {
    const totals = { jsGzip: 0, cssGzip: 0, rawTotal: 0 };
    for (const f of dist) {
      totals.rawTotal += f.raw.length;
      if (extname(f.path) === ".js") totals.jsGzip += gzipSync(f.raw, { level: 9 }).length;
      if (extname(f.path) === ".css") totals.cssGzip += gzipSync(f.raw, { level: 9 }).length;
    }
    for (const [k, limit] of Object.entries(LIMITS)) {
      if (totals[k] > limit) fail(out, "W-7", `${k} = ${totals[k]} B exceeds the ${limit} B budget`);
    }
  }

  // ---- W-8: CSP parity --------------------------------------------------------------------
  if (rustCsp === null) {
    fail(out, "W-8", "could not read WEB_UI_CSP from crates/dm-ipc/src/remote/web_ui.rs");
  } else if (rustCsp !== EXPECTED_CSP) {
    fail(out, "W-8", `Rust WEB_UI_CSP differs from the locked policy:\n  rust:     ${rustCsp}\n  expected: ${EXPECTED_CSP}`);
  }
  const shells = [
    ...sources.filter((s) => s.path.endsWith("index.html")),
    ...(dist ?? [])
      .filter((f) => extname(f.path) === ".html")
      .map((f) => ({ path: `dist/${f.path}`, text: f.raw.toString("utf8") })),
  ];
  for (const s of shells) {
    // Inline <script> / <style> blocks and inline event handlers would violate the CSP.
    if (/<script(?![^>]*\bsrc=)[^>]*>/i.test(s.text)) fail(out, "W-8", `${s.path} has an inline <script>`);
    if (/<style[\s>]/i.test(s.text)) fail(out, "W-8", `${s.path} has an inline <style>`);
    if (/\son[a-z]+\s*=/i.test(s.text)) fail(out, "W-8", `${s.path} has an inline event handler`);
    if (/http-equiv\s*=\s*["']?content-security-policy/i.test(s.text)) {
      fail(out, "W-8", `${s.path} sets a CSP <meta>; the policy comes from the response header only`);
    }
  }

  // ---- W-9: a single, CSRF-aware, same-origin fetch site -----------------------------------
  for (const s of code.filter((c) => /\.(ts|svelte)$/.test(c.path))) {
    const isApi = s.path.replace(/\\/g, "/").endsWith("src/lib/api.ts");
    const uses = /(^|[^.\w])fetch\s*\(/.test(s.text);
    if (uses && !isApi) fail(out, "W-9", `${s.path} calls fetch(); only src/lib/api.ts may`);
    if (/\bXMLHttpRequest\b|\bnavigator\s*\.\s*sendBeacon\b/.test(s.text)) {
      fail(out, "W-9", `${s.path} uses a non-fetch network API`);
    }
    if (/\bnew\s+(EventSource)\b/.test(s.text)) fail(out, "W-9", `${s.path} uses EventSource`);
    if (isApi) {
      if (!/X-Downdeck-CSRF/.test(s.text)) fail(out, "W-9", "src/lib/api.ts never sends X-Downdeck-CSRF");
      if (!/credentials:\s*"same-origin"/.test(s.text)) fail(out, "W-9", 'src/lib/api.ts must use credentials: "same-origin"');
      if (/fetch\s*\(\s*["'`]\s*(https?:)?\/\//.test(s.text)) fail(out, "W-9", "api.ts fetches a cross-origin URL");
      if (/[?&](token|key|api_key|apikey|access_token)=/i.test(s.text)) {
        fail(out, "W-9", "api.ts puts a credential in a URL");
      }
    }
    // Tokens must never travel in URLs, WebSocket URLs included.
    if (/new\s+WebSocket\s*\(/.test(s.text) && /[?&](token|key|api_key)=/i.test(s.text)) {
      fail(out, "W-9", `${s.path} puts a credential in a WebSocket URL`);
    }
  }

  // ---- W-10: installable, but without a service worker, and independent of its location -----
  const files = [
    ...code.map((s) => ({ path: s.path, text: s.text })),
    ...(dist ?? [])
      .filter((f) => /\.(m?js|html)$/.test(f.path))
      .map((f) => ({ path: `dist/${f.path}`, text: f.raw.toString("utf8") })),
  ];
  for (const f of files) {
    for (const rx of FORBIDDEN_WORKER) {
      if (rx.test(f.text)) fail(out, "W-10", `${f.path} may register a service worker (${rx})`);
    }
  }
  for (const path of [...sources.map((s) => s.path), ...(dist ?? []).map((f) => `dist/${f.path}`)]) {
    if (WORKER_FILE.test(path)) fail(out, "W-10", `${path} looks like a service worker`);
  }
  for (const s of code) {
    if (/["'`]\/v1\//.test(s.text)) fail(out, "W-10", `${s.path} names an API path that starts with /`);
  }
  if (dist) {
    checkManifest(out, dist);
    for (const f of dist.filter((d) => extname(d.path) === ".html")) {
      const text = f.raw.toString("utf8");
      if (/\b(src|href)\s*=\s*["']?\//i.test(text)) fail(out, "W-10", `built ${f.path} has a URL that starts with /`);
      if (/<base\b/i.test(text)) fail(out, "W-10", `built ${f.path} has a <base>`);
    }
    for (const f of dist.filter((d) => extname(d.path) === ".css")) {
      if (/url\(\s*["']?\//i.test(f.raw.toString("utf8"))) fail(out, "W-10", `built ${f.path} has a URL that starts with /`);
    }
  }
  return out;
}

/** The members a browser needs to offer an installation, every URL relative and in `dist/`. */
function checkManifest(out, dist) {
  const bad = (message) => fail(out, "W-10", `${MANIFEST}: ${message}`);
  const file = dist.find((f) => f.path === MANIFEST);
  if (!file) return bad("missing from dist/");
  let m;
  try {
    m = JSON.parse(file.raw.toString("utf8"));
  } catch {
    return bad("not valid JSON");
  }
  if (m === null || typeof m !== "object") return bad("not an object");
  if (typeof m.name !== "string" || m.name === "") bad("has no name");
  if (m.display !== "standalone") bad("display must be standalone");
  for (const key of ["start_url", "scope"]) {
    if (m[key] !== "./") bad(`${key} must be "./"`);
  }
  // `id` is resolved against the origin, not the page: two daemons below one host would be one app.
  // Without it, the identity is the start URL.
  if ("id" in m) bad("must not have an id");
  const text = file.raw.toString("utf8");
  if (/[a-z][a-z0-9+.-]*:\/\/|\bdata:|"\s*\//i.test(text)) bad("contains an absolute or data: URL");
  const icons = Array.isArray(m.icons) ? m.icons : [];
  for (const [size, purpose] of [[192, "any"], [512, "any"], [512, "maskable"]]) {
    const found = icons.some((i) => i.sizes === `${size}x${size}` && (i.purpose ?? "any") === purpose);
    if (!found) bad(`has no ${size} px icon for "${purpose}"`);
  }
  for (const icon of icons) {
    const png = dist.find((f) => f.path === icon.src)?.raw;
    // A PNG file: signature, then the IHDR chunk with width and height.
    if (!png || png.length < 24 || png.readUInt32BE(0) !== 0x89504e47) bad(`${icon.src} is not a PNG in dist/`);
    else if (`${png.readUInt32BE(16)}x${png.readUInt32BE(20)}` !== icon.sizes) bad(`${icon.src} is not ${icon.sizes}`);
  }
}

// ---------------------------------------------------------------------------------------------
// CLI: gather the real tree
// ---------------------------------------------------------------------------------------------

const walk = (dir) =>
  existsSync(dir)
    ? readdirSync(dir).flatMap((name) => {
        const p = join(dir, name);
        return statSync(p).isDirectory() ? walk(p) : [p];
      })
    : [];

/** Extracts `WEB_UI_CSP` from the Rust source (`pub const WEB_UI_CSP: &str = "...";`). */
export function extractRustCsp(rustSource) {
  const m = /pub const WEB_UI_CSP:\s*&str\s*=\s*"([^"]*)";/.exec(rustSource);
  return m ? m[1] : null;
}

export function loadInputs(root) {
  const read = (p) => readFileSync(p, "utf8");
  const sources = walk(join(root, "src")).map((p) => ({
    path: relative(root, p).replace(/\\/g, "/"),
    text: read(p),
  }));
  sources.push({ path: "index.html", text: read(join(root, "index.html")) });
  const distDir = join(root, "dist");
  const dist = existsSync(distDir)
    ? walk(distDir).map((p) => ({ path: relative(distDir, p).replace(/\\/g, "/"), raw: readFileSync(p) }))
    : null;
  const rustPath = join(root, "..", "..", "crates", "dm-ipc", "src", "remote", "web_ui.rs");
  return {
    pkg: JSON.parse(read(join(root, "package.json"))),
    lock: existsSync(join(root, "package-lock.json")) ? JSON.parse(read(join(root, "package-lock.json"))) : null,
    sources,
    dist,
    rustCsp: existsSync(rustPath) ? extractRustCsp(read(rustPath)) : null,
  };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = fileURLToPath(new URL("../", import.meta.url));
  const inputs = loadInputs(root);
  if (!inputs.dist) console.warn("note: dist/ not built; W-5/W-6 built-CSS and W-7 budget checks skipped");
  const failures = checkAll(inputs);
  if (failures.length > 0) {
    for (const f of failures) console.error(`${f.rule}: ${f.message}`);
    process.exit(1);
  }
  console.log("Web UI security assertions PASSED (W-1..W-10).");
}
