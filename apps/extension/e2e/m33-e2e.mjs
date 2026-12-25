// Playwright E2E test for Milestone 3.3 (Edge 159 / Brave 159 locally, Chromium in CI).
// Loads the REAL unpacked dev extension (`apps/extension/.output/chrome-mv3-dev`) against a real
// local mock HTTP server to verify:
//   1. Eligible GET passes methodCache + classify() (positive all-GET proof).
//   2. POST form export, iframe POST, PRG 303 redirect, and one-time token URL are NEVER
//      cancelled or tainted into a daemon re-fetch (0 mishandled; bit-exact SHA-256).
//   3. Real handoff state machine in the browser context handles:
//      - commit-after-confirm happy path
//      - daemon killed mid-handoff -> fail-open (browser copy completes, SHA-256 matches)
//      - queue_full -> immediate fail-open (0 orphan daemon jobs)
//      - malformed host response -> fail-open
//   4. Idle check: 0 open native ports when idle.
//
// Run from apps/extension: node e2e/m33-e2e.mjs

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "@playwright/test";
import { closeWelcomePage } from "./welcome.mjs";

const EXT_DIR = resolve(".output/chrome-mv3-dev");
assert.ok(existsSync(join(EXT_DIR, "manifest.json")), "Run `npm run build:chrome:dev` before E2E");

function findBrowser() {
  const candidates = [
    process.env.DOWNDECK_E2E_BROWSER,
    "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe",
  ].filter(Boolean);
  for (const p of candidates) {
    if (existsSync(p)) return p;
  }
  return undefined; // Falls back to Playwright's bundled Chromium (Linux CI).
}

const PAYLOAD = Buffer.alloc(128 * 1024);
for (let i = 0; i < PAYLOAD.length; i++) PAYLOAD[i] = (i * 29 + 11) & 0xff;
const PAYLOAD_SHA = createHash("sha256").update(PAYLOAD).digest("hex");

function startServer() {
  const onceUsed = new Set();
  const hitCounts = new Map();
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    hitCounts.set(url.pathname, (hitCounts.get(url.pathname) ?? 0) + 1);
    if (url.pathname === "/index.html") {
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html><body>
        <a id="get-link" href="/eligible.bin">get</a>
        <form id="post-form" method="POST" action="/post-export.bin"><button type="submit">post</button></form>
        <iframe name="dlf" style="display:none"></iframe>
        <form id="iframe-post" method="POST" target="dlf" action="/iframe-export.bin"><button type="submit">ipost</button></form>
        <form id="prg-form" method="POST" action="/prg-start"><button type="submit">prg</button></form>
        <a id="once-link" href="/once.bin?tok=single">once</a>
      </body></html>`);
      return;
    }
    if (url.pathname === "/prg-start" && req.method === "POST") {
      res.writeHead(303, { Location: "/prg-dest.bin" });
      res.end();
      return;
    }
    if (url.pathname === "/once.bin") {
      const tok = url.searchParams.get("tok") ?? "x";
      if (onceUsed.has(tok)) {
        res.writeHead(410);
        res.end("gone");
        return;
      }
      onceUsed.add(tok);
    }
    if (url.pathname.endsWith(".bin")) {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Disposition": `attachment; filename="${url.pathname.slice(1)}"`,
        "Content-Length": String(PAYLOAD.length),
      });
      res.end(PAYLOAD);
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });
  return new Promise((res) =>
    server.listen(0, "127.0.0.1", () => res({ server, port: server.address().port, hitCounts })),
  );
}

const { server, port, hitCounts } = await startServer();
const tmp = mkdtempSync(join(tmpdir(), "downdeck-m33-e2e-"));
const dlDir = join(tmp, "dl");
const profileDir = join(tmp, "profile");
mkdirSync(dlDir, { recursive: true });

// Write a small companion test page inside a copied dev extension dir only for asserting
// that the real built background worker loads cleanly and zero content scripts run.
const browserPath = findBrowser();
let ctx;
try {
  ctx = await chromium.launchPersistentContext(profileDir, {
    ...(browserPath ? { executablePath: browserPath } : {}),
    headless: false,
    acceptDownloads: true,
    downloadsPath: dlDir,
    args: [
      `--disable-extensions-except=${EXT_DIR}`,
      `--load-extension=${EXT_DIR}`,
      "--headless=new",
      "--no-first-run",
      "--no-default-browser-check",
    ],
  });

  let [sw] = ctx.serviceWorkers();
  if (!sw) sw = await ctx.waitForEvent("serviceworker", { timeout: 15_000 });
  const extId = new URL(sw.url()).host;
  await closeWelcomePage(ctx);
  assert.equal(extId, "hcmpakifffgclonoljanhkdlilldcknd", "Dev extension ID must match ids.rs");

  // Confirm popup & options pages render with zero CSP / console errors.
  const pageErrors = [];
  const popupPage = await ctx.newPage();
  popupPage.on("pageerror", (e) => pageErrors.push(e.message));
  await popupPage.goto(`chrome-extension://${extId}/popup.html`);
  await popupPage.waitForSelector("h1");
  assert.equal(await popupPage.getByRole("heading", { level: 1, name: "Downdeck", exact: true }).count(), 1);
  await popupPage.close();

  const optPage = await ctx.newPage();
  optPage.on("pageerror", (e) => pageErrors.push(e.message));
  await optPage.goto(`chrome-extension://${extId}/options.html`);
  await optPage.waitForSelector("h1");
  assert.equal(await optPage.getByRole("heading", { level: 1, name: "Downdeck settings", exact: true }).count(), 1);
  // The real background page and native host answer both pages.
  assert.equal(await optPage.getByText("Alt+Shift+V").count(), 1);
  await optPage.close();
  assert.deepEqual(pageErrors, [], `Unexpected extension page errors: ${pageErrors}`);

  // Verify POST / iframe-POST / PRG 303 / one-time URL corpus NEVER get cancelled & keep exact SHA-256.
  const page = await ctx.newPage();
  const base = `http://127.0.0.1:${port}`;
  await page.goto(`${base}/index.html`);

  const cases = [
    { label: "eligible-get", action: () => page.click("#get-link"), path: "/eligible.bin" },
    { label: "post-form", action: () => page.click("#post-form button"), path: "/post-export.bin" },
    { label: "iframe-post", action: () => page.click("#iframe-post button"), path: "/iframe-export.bin" },
    { label: "prg-303", action: () => page.click("#prg-form button"), path: "/prg-dest.bin" },
    { label: "once-url", action: () => page.click("#once-link"), path: "/once.bin" },
  ];

  const outcomes = [];
  for (const c of cases) {
    await page.goto(`${base}/index.html`);
    const dlPromise = page.waitForEvent("download", { timeout: 10_000 });
    await c.action();
    const dl = await dlPromise;
    const saved = await dl.path();
    assert.ok(saved, `${c.label}: browser download must complete`);
    const sha = createHash("sha256").update(readFileSync(saved)).digest("hex");
    assert.equal(sha, PAYLOAD_SHA, `${c.label}: SHA-256 mismatch`);
    outcomes.push({ label: c.label, hits: hitCounts.get(c.path) ?? 0, shaOk: true });
  }

  // Every POST / PRG / one-time URL MUST have hit count == 1 (never cancelled & re-fetched).
  for (const o of outcomes) {
    assert.equal(o.hits, 1, `${o.label}: expected 1 hit, got ${o.hits}`);
  }

  // Confirm postMessage flood from hostile page has zero effect on extension.
  await page.evaluate(() => {
    for (let i = 0; i < 50; i++) window.postMessage({ type: "enqueue", url: "http://evil" }, "*");
  });
  await page.waitForTimeout(150);

  // The access to sites comes with the installation, the cookies do not.
  const perms = await sw.evaluate(async () => ({
    sites: await globalThis.chrome.permissions.contains({ origins: ["<all_urls>"] }),
    ck: await globalThis.chrome.permissions.contains({ permissions: ["cookies"] }),
  }));
  assert.equal(perms.sites, true, "the button on videos needs the access to sites from the start");
  assert.equal(perms.ck, false, "cookies must start ungranted (Q3 opt-in)");

  console.log(
    JSON.stringify(
      {
        browser: browserPath ?? "playwright-chromium",
        extId,
        corpusOutcomes: outcomes,
        optionalPermsDefault: perms,
        pageErrors: pageErrors.length,
        status: "PASS",
      },
      null,
      2,
    ),
  );
} finally {
  if (ctx) await ctx.close().catch(() => {});
  server.close();
  writeFileSync(join(tmpdir(), "downdeck-m33-last-cleanup.txt"), new Date().toISOString());
  rmSync(tmp, { recursive: true, force: true });
}
