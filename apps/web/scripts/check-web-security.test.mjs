import { describe, expect, it } from "vitest";
import {
  EXPECTED_CSP,
  EXPECTED_DEPS,
  EXPECTED_DEV_DEPS,
  LIMITS,
  checkAll,
  extractRustCsp,
  stripComments,
  loadInputs,
} from "./check-web-security.mjs";

const clone = (o) => JSON.parse(JSON.stringify(o));

/** The first bytes of a square PNG file, up to its height. */
function png(size) {
  const raw = Buffer.alloc(24);
  raw.write("\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "latin1");
  raw.writeUInt32BE(size, 16);
  raw.writeUInt32BE(size, 20);
  return raw;
}

const MANIFEST = {
  name: "x",
  start_url: "./",
  scope: "./",
  display: "standalone",
  icons: [
    ...[192, 512].map((n) => ({ src: `icon-${n}.png`, sizes: `${n}x${n}`, type: "image/png" })),
    { src: "icon-512-maskable.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
  ],
};

/** A minimal tree that satisfies every rule. */
function good() {
  return {
    pkg: { dependencies: clone(EXPECTED_DEPS), devDependencies: clone(EXPECTED_DEV_DEPS), scripts: { build: "vite build" } },
    lock: {
      packages: {
        "": {},
        "node_modules/svelte": { resolved: "https://registry.npmjs.org/svelte/-/svelte-5.61.1.tgz", integrity: "sha512-abc" },
        "node_modules/fsevents": { resolved: "https://registry.npmjs.org/fsevents/-/fsevents-2.3.3.tgz", integrity: "sha512-def", hasInstallScript: true },
      },
    },
    sources: [
      { path: "index.html", text: '<!doctype html><html><head><title>x</title></head><body><div id="app"></div><script type="module" src="/src/main.ts"></script></body></html>' },
      { path: "src/main.ts", text: 'import { mount } from "svelte"; mount(App, { target: document.body });' },
      {
        path: "src/lib/api.ts",
        text: 'const CSRF = "X-Downdeck-CSRF"; export const call = (p: string) => fetch(p, { credentials: "same-origin", headers: { [CSRF]: "x" } });',
      },
      { path: "src/app.css", text: "body { color: var(--text-primary); }" },
    ],
    dist: [
      { path: "index.html", raw: Buffer.from('<!doctype html><script type="module" src="./assets/a.js"></script>') },
      { path: "manifest.webmanifest", raw: Buffer.from(JSON.stringify(MANIFEST)) },
      { path: "icon-192.png", raw: png(192) },
      { path: "icon-512.png", raw: png(512) },
      { path: "icon-512-maskable.png", raw: png(512) },
      { path: "assets/a.js", raw: Buffer.from("console.log(1)") },
      { path: "assets/a.css", raw: Buffer.from("body{color:red}") },
    ],
    rustCsp: EXPECTED_CSP,
  };
}

const rules = (inputs) => [...new Set(checkAll(inputs).map((f) => f.rule))];

describe("check-web-security: the baseline and the real tree", () => {
  it("accepts a clean fixture", () => {
    expect(checkAll(good())).toEqual([]);
  });

  it("accepts the real apps/web tree (including the Rust CSP constant)", () => {
    // vitest runs with cwd = apps/web
    const inputs = loadInputs(process.cwd());
    expect(inputs.rustCsp, "WEB_UI_CSP must be readable from web_ui.rs").toBe(EXPECTED_CSP);
    expect(checkAll(inputs)).toEqual([]);
  });

  it("ignores prose in comments but not code", () => {
    const a = good();
    a.sources.push({ path: "src/x.ts", text: "// never use localStorage here (https://example.com)\n/* eval(x) */ const ok = 1;" });
    a.sources.push({ path: "src/y.css", text: "/* no backdrop-filter or blur( ever */ a { color: red }" });
    a.sources.push({ path: "src/z.svelte", text: "<!-- {@html x} is banned -->\n<p>hi</p>" });
    a.sources.push({ path: "src/t.test.ts", text: "localStorage.x; https://example.com" });
    expect(checkAll(a)).toEqual([]);
    expect(stripComments("a.ts", 'const u = "https://x.example";')).toContain("https://x.example");
  });

  it("extracts the Rust constant", () => {
    expect(extractRustCsp('pub const WEB_UI_CSP: &str = "a; b";')).toBe("a; b");
    expect(extractRustCsp("nothing")).toBeNull();
  });
});

describe("negative fixtures: every rule fails on its own violation", () => {
  it("W-1 @tauri-apps in manifest, lockfile and sources", () => {
    const a = good();
    a.pkg.dependencies["@tauri-apps/api"] = "2.13.0";
    expect(rules(a)).toContain("W-1");
    const b = good();
    b.lock.packages["node_modules/@tauri-apps/api"] = { resolved: "https://registry.npmjs.org/x", integrity: "sha512-x" };
    expect(rules(b)).toContain("W-1");
    const c = good();
    c.sources.push({ path: "src/x.ts", text: 'import { invoke } from "@tauri-apps/api/core";' });
    expect(rules(c)).toContain("W-1");
  });

  it("W-2 unpinned / unknown deps, install hooks, non-registry or integrity-less lock entries", () => {
    const a = good();
    a.pkg.devDependencies.svelte = "^5.61.1";
    expect(rules(a)).toContain("W-2");
    const b = good();
    b.pkg.dependencies["left-pad"] = "1.3.0";
    expect(rules(b)).toContain("W-2");
    const c = good();
    c.pkg.scripts.postinstall = "node evil.js";
    expect(rules(c)).toContain("W-2");
    const d = good();
    d.lock.packages["node_modules/evil"] = { resolved: "https://evil.example/evil.tgz", integrity: "sha512-x" };
    expect(rules(d)).toContain("W-2");
    const e = good();
    e.lock.packages["node_modules/noint"] = { resolved: "https://registry.npmjs.org/noint/-/noint-1.0.0.tgz" };
    expect(rules(e)).toContain("W-2");
    const f = good();
    f.lock.packages["node_modules/hook"] = { resolved: "https://registry.npmjs.org/hook/-/hook-1.0.0.tgz", integrity: "sha512-x", hasInstallScript: true };
    expect(rules(f)).toContain("W-2");
    const g = good();
    g.lock = null;
    expect(rules(g)).toContain("W-2");
  });

  it("W-3 every client-side storage API", () => {
    for (const bad of ["localStorage.setItem('a','b')", "sessionStorage.x", "indexedDB.open('x')", "const c = document.cookie;"]) {
      const a = good();
      a.sources.push({ path: "src/x.ts", text: bad });
      expect(rules(a), bad).toContain("W-3");
    }
  });

  it("W-4 dynamic HTML and code evaluation", () => {
    for (const bad of ["{@html raw}", "el.innerHTML = x", "el.outerHTML = x", "el.insertAdjacentHTML('a','b')", "document.write('x')", "eval('1')", "new Function('return 1')"]) {
      const a = good();
      a.sources.push({ path: "src/x.svelte", text: bad });
      expect(rules(a), bad).toContain("W-4");
    }
  });

  it("W-5 remote URLs, protocol-relative URLs, data: images, remote @import", () => {
    for (const bad of [
      'const u = "https://cdn.example.com/x.js";',
      "const u = 'http://example.com';",
      '<img src="//cdn.example.com/a.png">',
      '<img src="data:image/png;base64,AAAA">',
      ".a{background:url(data:image/svg+xml;base64,AAAA)}",
      '@import "https://fonts.example/x.css";',
    ]) {
      const a = good();
      a.sources.push({ path: "src/x.svelte", text: bad });
      expect(rules(a), bad).toContain("W-5");
    }
    const built = good();
    built.dist.push({ path: "assets/b.css", raw: Buffer.from("a{background:url(https://x.example/a.png)}") });
    expect(rules(built)).toContain("W-5");
  });

  it("W-6 backdrop-filter, blur and gradients (sources and built CSS)", () => {
    for (const bad of ["a{backdrop-filter:blur(4px)}", "a{filter:blur(2px)}", "a{background:linear-gradient(red,blue)}", "a{background:radial-gradient(red,blue)}", "a{background:conic-gradient(red,blue)}"]) {
      const a = good();
      a.sources.push({ path: "src/x.css", text: bad });
      expect(rules(a), bad).toContain("W-6");
      const b = good();
      b.dist.push({ path: "assets/b.css", raw: Buffer.from(bad) });
      expect(rules(b), `built ${bad}`).toContain("W-6");
    }
  });

  it("W-7 JS gzip, CSS gzip and raw-size budgets", () => {
    // Incompressible pseudo-random data so gzip cannot shrink it below the limit.
    const noise = (n) => {
      const b = Buffer.alloc(n);
      let x = 123456789;
      for (let i = 0; i < n; i++) {
        x = (Math.imul(x, 1664525) + 1013904223) >>> 0;
        b[i] = x >>> 24;
      }
      return b;
    };
    const js = good();
    js.dist.push({ path: "assets/big.js", raw: noise(LIMITS.jsGzip + 5000) });
    expect(checkAll(js).filter((f) => f.rule === "W-7").length).toBeGreaterThan(0);
    const css = good();
    css.dist.push({ path: "assets/big.css", raw: noise(LIMITS.cssGzip + 2000) });
    expect(rules(css)).toContain("W-7");
    const raw = good();
    raw.dist.push({ path: "assets/blob.bin", raw: Buffer.alloc(LIMITS.rawTotal + 1) });
    expect(rules(raw)).toContain("W-7");
  });

  it("W-8 CSP drift in Rust, an unreadable constant, inline code or a CSP <meta> in the shell", () => {
    for (const mutated of [
      EXPECTED_CSP.replace("img-src 'self'", "img-src 'self' data:"),
      EXPECTED_CSP.replace("script-src 'self'", "script-src 'self' 'unsafe-inline'"),
      EXPECTED_CSP.replace("connect-src 'self'", "connect-src *"),
      EXPECTED_CSP.replace("frame-ancestors 'none'", "frame-ancestors 'self'"),
      `${EXPECTED_CSP};`,
      "",
    ]) {
      const a = good();
      a.rustCsp = mutated;
      expect(rules(a), mutated).toContain("W-8");
    }
    const unreadable = good();
    unreadable.rustCsp = null;
    expect(rules(unreadable)).toContain("W-8");
    for (const shell of [
      "<script>alert(1)</script>",
      "<style>a{}</style>",
      '<button onclick="x()">',
      '<meta http-equiv="Content-Security-Policy" content="default-src *">',
    ]) {
      const a = good();
      a.sources[0].text = `<html><body>${shell}</body></html>`;
      expect(rules(a), shell).toContain("W-8");
      const b = good();
      b.dist.push({ path: "other.html", raw: Buffer.from(shell) });
      expect(rules(b), `built ${shell}`).toContain("W-8");
    }
  });

  it("W-9 fetch discipline: single site, credentials, CSRF header, no URL credentials, no other transports", () => {
    const other = good();
    other.sources.push({ path: "src/x.ts", text: "fetch('/v1/health')" });
    expect(rules(other)).toContain("W-9");
    const noCsrf = good();
    noCsrf.sources.find((s) => s.path === "src/lib/api.ts").text = 'fetch("/v1/x", { credentials: "same-origin" })';
    expect(rules(noCsrf)).toContain("W-9");
    const noCreds = good();
    noCreds.sources.find((s) => s.path === "src/lib/api.ts").text = 'const h = "X-Downdeck-CSRF"; fetch("/v1/x")';
    expect(rules(noCreds)).toContain("W-9");
    const urlKey = good();
    urlKey.sources.find((s) => s.path === "src/lib/api.ts").text += ' const u = "/v1/events?token=abc";';
    expect(rules(urlKey)).toContain("W-9");
    for (const bad of ["new XMLHttpRequest()", "navigator.sendBeacon('/x')", "new EventSource('/v1/events')", "new WebSocket(u + '?key=abc')"]) {
      const a = good();
      a.sources.push({ path: "src/x.ts", text: bad });
      expect(rules(a), bad).toContain("W-9");
    }
  });

  it("W-10 service workers in sources, in built files and by file name", () => {
    for (const bad of [
      'navigator.serviceWorker.register("sw.js")',
      'navigator["serviceWorker"]',
      'const n = navigator; n[key].register("x.js")',
      'navigator["service" + "Worker"]',
    ]) {
      const a = good();
      a.sources.push({ path: "src/x.ts", text: bad });
      expect(rules(a), bad).toContain("W-10");
      const b = good();
      b.dist.push({ path: "assets/b.js", raw: Buffer.from(bad) });
      expect(rules(b), `built ${bad}`).toContain("W-10");
    }
    for (const path of ["sw.js", "assets/service-worker.js", "serviceWorker.mjs", "workbox-1a2b.js"]) {
      const a = good();
      a.dist.push({ path, raw: Buffer.from("") });
      expect(rules(a), path).toContain("W-10");
    }
  });

  it("W-10 a missing, broken or foreign web app manifest", () => {
    const withManifest = (text) => {
      const a = good();
      a.dist.find((f) => f.path === "manifest.webmanifest").raw = Buffer.from(text);
      return a;
    };
    const missing = good();
    missing.dist = missing.dist.filter((f) => f.path !== "manifest.webmanifest");
    expect(rules(missing)).toEqual(["W-10"]);
    for (const text of ["", "null", "{}", "[]"]) expect(rules(withManifest(text)), text).toEqual(["W-10"]);
    for (const change of [
      { name: "" },
      { display: "browser" },
      { start_url: "/" },
      { scope: "https://nas.example/" },
      { id: "./" },
      { icons: MANIFEST.icons.slice(1) },
      { icons: MANIFEST.icons.filter((i) => i.purpose !== "maskable") },
      { icons: MANIFEST.icons.filter((i) => i.sizes !== "512x512" || i.purpose === "maskable") },
      { icons: [...MANIFEST.icons, { src: "data:image/png;base64,AA", sizes: "1x1" }] },
      { icons: [...MANIFEST.icons, { src: "none.png", sizes: "1x1" }] },
      { icons: [...MANIFEST.icons, { src: "icon-192.png", sizes: "256x256" }] },
      { screenshots: [{ src: "//cdn.example/a.png" }] },
    ]) {
      const text = JSON.stringify({ ...MANIFEST, ...change });
      expect(rules(withManifest(text)), text).toEqual(["W-10"]);
    }
  });

  it("W-10 URLs that would leave a base path", () => {
    const api = good();
    api.sources.find((s) => s.path === "src/lib/api.ts").text += ' call("/v1/health");';
    expect(rules(api)).toEqual(["W-10"]);
    for (const [path, text] of [
      ["index.html", '<script type="module" src="/assets/a.js"></script>'],
      ["index.html", '<link rel="manifest" href="/manifest.webmanifest">'],
      ["index.html", '<base href="./">'],
      ["assets/a.css", "a{background:url(/assets/x.png)}"],
    ]) {
      const a = good();
      a.dist.find((f) => f.path === path).raw = Buffer.from(text);
      expect(rules(a), text).toEqual(["W-10"]);
    }
  });
});
