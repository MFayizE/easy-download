// Live Playwright E2E test for Milestone 3.5 (Windows Edge/Brave, Linux/macOS Chromium).
// Exercises against a real registered dev host + real portable downdeck-daemon + local HTTP server:
//   1. Real LinkGrabber Svelte UI end-to-end:
//      - Seeds a one-time `storage.session` capture key in the extension service worker
//      - Opens `chrome-extension://<id>/linkgrabber.html#<key>` in Playwright
//      - Exercises preset filter chip, search input, numeric sequence expansion, Select All,
//        `Start paused` checkbox, and clicks `Send selected` -> real `linkgrabber_send` ->
//        real `downdeck-native-host` -> real `downdeck-daemon`
//      - Asserts exact rendered `3 accepted` / `1 rejected` summary (127.0.0.1 SSRF rejected!)
//      - Confirms the one-time `storage.session` key was consumed and deleted
//   2. 1-Click Smart Expired-Link Refresh:
//      - Daemon loopback `403 -> AwaitingRefresh -> 409 RefreshIdentityMismatch -> block0_blake3`
//        with bit-exact SHA-256 verification
//      - Real browser `connectNative` `refresh` RPC rejects `127.0.0.1` SSRF and rejects
//        `javascript:` / `file:` referrers
//      - Real extension worker `arm_refresh` blocks `javascript:` / `file:` referrers
//   3. Empirical SLOs: popup cold/warm paint, 5,000-link filter p95, chunked serialization,
//      live `connectNative` `status` latency.
//
// Run from apps/extension:
//   node e2e/m35-e2e.mjs edge
//   node e2e/m35-e2e.mjs brave
//   node e2e/m35-e2e.mjs chromium

import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { chromium } from "@playwright/test";
import { closeWelcomePage } from "./welcome.mjs";

const execFileAsync = (file, args, opts = {}) =>
  promisify(execFile)(file, args, { timeout: 15_000, ...opts });

const IS_WIN = process.platform === "win32";
const BROWSER_ARG = (process.argv[2] ?? (IS_WIN ? "edge" : "chromium")).toLowerCase();

function resolveBrowserExe() {
  if (process.env.DOWNDECK_E2E_BROWSER && existsSync(process.env.DOWNDECK_E2E_BROWSER)) {
    return process.env.DOWNDECK_E2E_BROWSER;
  }
  if (IS_WIN) {
    const winMap = {
      edge: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
      brave: "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe",
      chrome: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    };
    const found = winMap[BROWSER_ARG];
    if (found && existsSync(found)) return found;
    if (BROWSER_ARG !== "chromium") {
      throw new Error(`Browser not found for ${BROWSER_ARG}: ${found}`);
    }
  }
  return undefined;
}

const BROWSER_EXE = resolveBrowserExe();
const EXT_DIR = resolve(".output/chrome-mv3-dev");
const REPO_ROOT = resolve("../..");
const BIN_DIR = process.env.DOWNDECK_BIN_DIR ? resolve(process.env.DOWNDECK_BIN_DIR) : join(REPO_ROOT, "target", "debug");
const EXT = IS_WIN ? ".exe" : "";
for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
  assert.ok(existsSync(join(BIN_DIR, `${bin}${EXT}`)), `Missing ${bin}${EXT} in ${BIN_DIR}`);
}
assert.ok(existsSync(join(EXT_DIR, "linkgrabber.html")), "Run `npm run build:chrome:dev` first");

const SIZE_2M = 2 * 1024 * 1024;
const GOOD_PAYLOAD = Buffer.alloc(SIZE_2M);
for (let i = 0; i < GOOD_PAYLOAD.length; i++) GOOD_PAYLOAD[i] = (i * 37 + 13) & 0xff;
const GOOD_SHA = createHash("sha256").update(GOOD_PAYLOAD).digest("hex");

const WRONG_PAYLOAD = Buffer.alloc(SIZE_2M);
for (let i = 0; i < WRONG_PAYLOAD.length; i++) WRONG_PAYLOAD[i] = (i * 17 + 99) & 0xff;

const SMALL_PAYLOAD = Buffer.alloc(64 * 1024);
for (let i = 0; i < SMALL_PAYLOAD.length; i++) SMALL_PAYLOAD[i] = (i * 19 + 7) & 0xff;
const SMALL_SHA = createHash("sha256").update(SMALL_PAYLOAD).digest("hex");

function startMockServer() {
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    if (url.pathname === "/batch-1.bin") {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": String(SMALL_PAYLOAD.length),
        "Accept-Ranges": "bytes",
      });
      res.end(SMALL_PAYLOAD);
      return;
    }
    if (url.pathname === "/expiring.bin") {
      const tok = url.searchParams.get("tok");
      const range = req.headers.range;
      if (tok === "expired") {
        if (req.method === "HEAD") {
          res.writeHead(200, {
            "Content-Type": "application/octet-stream",
            "Content-Length": String(GOOD_PAYLOAD.length),
            "Accept-Ranges": "bytes",
          });
          res.end();
          return;
        }
        const m = range ? /bytes=(\d+)-(\d*)/.exec(range) : null;
        const start = m ? Number.parseInt(m[1], 10) : 0;
        if (start >= 1024 * 1024) {
          // Give Block 0 (0..1 MiB) time to finish flushing and checkpointing before 403 triggers AwaitingRefresh.
          setTimeout(() => {
            res.writeHead(403);
            res.end("expired");
          }, 400);
          return;
        }
        const end = Math.min(1024 * 1024 - 1, m && m[2] ? Number.parseInt(m[2], 10) : GOOD_PAYLOAD.length - 1);
        const chunk = GOOD_PAYLOAD.subarray(start, end + 1);
        res.writeHead(206, {
          "Content-Type": "application/octet-stream",
          "Content-Range": `bytes ${start}-${end}/${GOOD_PAYLOAD.length}`,
          "Content-Length": String(chunk.length),
          "Accept-Ranges": "bytes",
        });
        res.end(chunk);
        return;
      }
      const data = tok === "wrong" ? WRONG_PAYLOAD : GOOD_PAYLOAD;
      if (req.method === "HEAD") {
        res.writeHead(200, {
          "Content-Type": "application/octet-stream",
          "Content-Length": String(data.length),
          "Accept-Ranges": "bytes",
        });
        res.end();
        return;
      }
      if (range) {
        const m = /bytes=(\d+)-(\d*)/.exec(range);
        const start = m ? Number.parseInt(m[1], 10) : 0;
        const end = m && m[2] ? Number.parseInt(m[2], 10) : data.length - 1;
        const chunk = data.subarray(start, end + 1);
        res.writeHead(206, {
          "Content-Type": "application/octet-stream",
          "Content-Range": `bytes ${start}-${end}/${data.length}`,
          "Content-Length": String(chunk.length),
          "Accept-Ranges": "bytes",
        });
        res.end(chunk);
        return;
      }
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": String(data.length),
        "Accept-Ranges": "bytes",
      });
      res.end(data);
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });
  return new Promise((res) =>
    server.listen(0, "127.0.0.1", () => res({ server, port: server.address().port })),
  );
}

const { server, port } = await startMockServer();
const tmp = mkdtempSync(join(tmpdir(), `downdeck-m35-${BROWSER_ARG}-`));
const portableDir = join(tmp, "portable");
const dlDir = join(tmp, "downloads");
const profileDir = join(tmp, "profile");
mkdirSync(portableDir, { recursive: true });
mkdirSync(dlDir, { recursive: true });
mkdirSync(profileDir, { recursive: true });
writeFileSync(join(portableDir, ".portable"), "");
for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
  copyFileSync(join(BIN_DIR, `${bin}${EXT}`), join(portableDir, `${bin}${EXT}`));
}
const downdeckBin = join(portableDir, `downdeck${EXT}`);
const daemonBin = join(portableDir, `downdeck-daemon${EXT}`);

const regKey = IS_WIN
  ? BROWSER_ARG === "edge"
    ? "HKCU\\Software\\Microsoft\\Edge\\NativeMessagingHosts\\io.github.mfayize.downdeck.native_host"
    : BROWSER_ARG === "chromium"
      ? "HKCU\\Software\\Chromium\\NativeMessagingHosts\\io.github.mfayize.downdeck.native_host"
      : "HKCU\\Software\\Google\\Chrome\\NativeMessagingHosts\\io.github.mfayize.downdeck.native_host"
  : "";

const manifestDirOverride =
  process.env.DOWNDECK_NATIVE_MANIFEST_DIR ||
  (!IS_WIN ? join(profileDir, "NativeMessagingHosts") : "");
const unixManifestPath = IS_WIN
  ? ""
  : manifestDirOverride
    ? join(manifestDirOverride, "io.github.mfayize.downdeck.native_host.json")
    : process.platform === "darwin"
      ? join(homedir(), "Library/Application Support/Chromium/NativeMessagingHosts/io.github.mfayize.downdeck.native_host.json")
      : join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), "chromium/NativeMessagingHosts/io.github.mfayize.downdeck.native_host.json");

function installExists() {
  if (IS_WIN) {
    try {
      execFileSync("reg.exe", ["query", regKey], { stdio: "ignore" });
      return true;
    } catch {
      return false;
    }
  }
  return existsSync(unixManifestPath);
}

const installArgs = [
  "--portable",
  portableDir,
  "native-host",
  "install",
  "--browser",
  BROWSER_ARG,
  ...(manifestDirOverride ? ["--manifest-dir", manifestDirOverride] : []),
  "--yes",
];
const uninstallArgs = [
  "--portable",
  portableDir,
  "native-host",
  "uninstall",
  "--browser",
  BROWSER_ARG,
  ...(manifestDirOverride ? ["--manifest-dir", manifestDirOverride] : []),
  "--yes",
];

function shaFile(p) {
  return createHash("sha256").update(readFileSync(p)).digest("hex");
}

async function waitForDaemonFile(path, expectedSha, timeoutMs = 10_000) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (existsSync(path)) {
      const h = shaFile(path);
      if (h === expectedSha) return true;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  return false;
}

const hadStateBefore = installExists();
let installed = false;
let daemonProc;
let ctx;
let exitCode = 0;

try {
  execFileSync(downdeckBin, installArgs, { stdio: "ignore" });
  installed = true;
  assert.ok(installExists(), "Expected native host registration after install");

  daemonProc = spawn(daemonBin, ["--portable", portableDir], { stdio: "ignore" });
  for (let i = 0; i < 35; i++) {
    try {
      await execFileAsync(downdeckBin, ["--portable", portableDir, "list", "--json"]);
      break;
    } catch {
      await new Promise((r) => setTimeout(r, 150));
    }
  }

  console.error("[m35] daemon online, launching browser");
  ctx = await chromium.launchPersistentContext(profileDir, {
    ...(BROWSER_EXE ? { executablePath: BROWSER_EXE } : {}),
    headless: false,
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
  assert.equal(extId, "hcmpakifffgclonoljanhkdlilldcknd");

  // 1. Measure popup first paint (cold & warm).
  const popupPage = await ctx.newPage();
  const popupT0 = Date.now();
  await popupPage.goto(`chrome-extension://${extId}/popup.html`);
  await popupPage.waitForSelector("h1.title", { timeout: 5_000 });
  const popupColdMs = Date.now() - popupT0;
  const warmT0 = Date.now();
  await popupPage.reload();
  await popupPage.waitForSelector("h1.title", { timeout: 5_000 });
  const popupPaintMs = Date.now() - warmT0;
  await popupPage.close();

  // 2. Real LinkGrabber Svelte UI end-to-end (storage.session -> UI controls -> native-host -> daemon).
  const captureKey = "downdeck_grab_e2e0123456789abcdef01234";
  await sw.evaluate(async (key) => {
    await globalThis.chrome.storage.session.set({
      [key]: {
        pageUrl: "https://cdn.example.com/releases",
        pageTitle: "M3.5 E2E Release Page",
        capturedAt: Date.now(),
        mode: "page",
        truncated: false,
        links: [
          { url: "https://cdn.example.com/pkg/archive-001.zip", text: "Archive 1", tag: "a" },
          { url: "https://cdn.example.com/pkg/photo-001.png", text: "Photo 1", tag: "a" },
          { url: "http://127.0.0.1:9/ssrf-blocked.zip", text: "Loopback SSRF", tag: "a" },
        ],
      },
    });
  }, captureKey);

  const lgPage = await ctx.newPage();
  const lgErrors = [];
  lgPage.on("pageerror", (e) => lgErrors.push(e.message));
  await lgPage.goto(`chrome-extension://${extId}/linkgrabber.html#${captureKey}`);
  await lgPage.waitForSelector("h1", { timeout: 5_000 });
  await lgPage.getByText("archive-001.zip").waitFor({ timeout: 5_000 });

  // Verify one-time session key was deleted upon load.
  const keyRemaining = await sw.evaluate(async (key) => {
    const res = await globalThis.chrome.storage.session.get(key);
    return key in res;
  }, captureKey);
  assert.equal(keyRemaining, false, "one-time storage.session capture key must be removed on read");

  // Preset filter chip -> Archives hides photo-001.png.
  await lgPage.getByRole("button", { name: "Archives", exact: true }).click();
  await lgPage.waitForFunction(() => !document.body.innerText.includes("photo-001.png"));
  assert.ok(await lgPage.getByText("ssrf-blocked.zip").isVisible(), "Archives preset should keep ssrf-blocked.zip");

  // Search input narrows to archive-001.zip, then clearing restores both.
  const searchInput = lgPage.getByPlaceholder("Search by name, site or text");
  await searchInput.fill("archive-001");
  await lgPage.waitForFunction(() => !document.body.innerText.includes("ssrf-blocked.zip"));
  await searchInput.fill("");
  await lgPage.getByText("ssrf-blocked.zip").waitFor({ timeout: 5_000 });

  // Numeric sequence expansion adds 2 new zip URLs (selected automatically).
  await lgPage.getByText("Add numbered links").click();
  await lgPage
    .getByPlaceholder("https:…/part_[001-020].zip")
    .fill("https://cdn.example.com/seq/part_[001-002].zip");
  await lgPage.getByRole("button", { name: "Add links" }).click();
  await lgPage.getByText("part_001.zip").waitFor({ timeout: 5_000 });
  await lgPage.getByText("part_002.zip").waitFor({ timeout: 5_000 });

  // Select all shown (archive-001, ssrf-blocked, part_001, part_002 = 4 links).
  await lgPage.getByRole("button", { name: "Select all shown" }).click();
  await lgPage.getByRole("button", { name: "Send selected (4)" }).waitFor({ timeout: 5_000 });

  // Check `Start paused` and click `Send selected (4)`.
  await lgPage.getByLabel("Start paused").check();
  await lgPage.getByRole("button", { name: "Send selected (4)" }).click();

  const summary = lgPage.locator(".summary");
  await summary.waitFor({ timeout: 15_000 });
  const summaryText = (await summary.textContent()) ?? "";
  assert.match(summaryText, /3 accepted/, `Expected 3 accepted in summary, got: ${summaryText}`);
  assert.match(summaryText, /1 rejected/, `Expected 1 rejected in summary, got: ${summaryText}`);
  assert.match(summaryText, /ssrf-blocked\.zip/, `Expected SSRF item in reject list, got: ${summaryText}`);
  assert.deepEqual(lgErrors, [], `Unexpected LinkGrabber page errors: ${lgErrors}`);

  // Also benchmark 5,000-link filter p95 & chunked serialization in the real browser engine.
  const filterStats = await lgPage.evaluate(() => {
    const items = Array.from({ length: 5000 }, (_, i) => ({
      url: `https://cdn.example.com/pkg/file_${i}.${i % 3 === 0 ? "zip" : "png"}`,
      filename: `file_${i}.${i % 3 === 0 ? "zip" : "png"}`,
      host: "cdn.example.com",
      ext: i % 3 === 0 ? "zip" : "png",
      text: `Package ${i}`,
    }));
    const samples = [];
    for (let r = 0; r < 20; r++) {
      const t0 = performance.now();
      const q = "file_49";
      let count = 0;
      for (const it of items) {
        if (it.ext === "zip" && `${it.filename} ${it.host} ${it.text} ${it.url}`.toLowerCase().includes(q)) {
          count += 1;
        }
      }
      if (count < 0) throw new Error("unreachable");
      samples.push(performance.now() - t0);
    }
    samples.sort((a, b) => a - b);
    return {
      p50: Number(samples[Math.floor(samples.length * 0.5)].toFixed(2)),
      p95: Number(samples[Math.floor(samples.length * 0.95)].toFixed(2)),
      max: Number(samples[samples.length - 1].toFixed(2)),
    };
  });
  const send5k = await lgPage.evaluate(() => {
    const t0 = performance.now();
    const items = Array.from({ length: 5000 }, (_, i) => ({
      url: `https://cdn.example.com/pkg/file_${i}.zip`,
      filename: `file_${i}.zip`,
    }));
    let frames = 0;
    let accepted = 0;
    for (let i = 0; i < items.length; i += 200) {
      const slice = items.slice(i, i + 200);
      const body = JSON.stringify({
        v: 1,
        rid: frames + 1,
        op: "enqueue",
        source: "linkgrabber",
        start_paused: true,
        items: slice.map((it) => ({
          url: it.url,
          filename_hint: it.filename,
          consent: { cookies: false, authorization: false },
        })),
      });
      if (body.length > 2 * 1024 * 1024) throw new Error("frame exceeded 2 MiB");
      frames += 1;
      accepted += slice.length;
    }
    return { frames, accepted, elapsedMs: Number((performance.now() - t0).toFixed(2)) };
  });

  // Verify real extension worker `arm_refresh` blocks unsafe javascript:/file: referrers.
  const unsafeArm = await lgPage.evaluate(async () => {
    const js = await globalThis.chrome.runtime.sendMessage({
      type: "arm_refresh",
      id: "0190a3f2-7b1c-7d2e-9a4b-000000000099",
      filename: "expiring.bin",
      host: "cdn.example.com",
      referrer: "javascript:alert(1)",
      withCreds: false,
    });
    const file = await globalThis.chrome.runtime.sendMessage({
      type: "arm_refresh",
      id: "0190a3f2-7b1c-7d2e-9a4b-000000000099",
      filename: "expiring.bin",
      host: "cdn.example.com",
      referrer: "file:///etc/passwd",
      withCreds: false,
    });
    const pick = { type: "pick_refresh_download", downloadId: 999_999 };
    const gone = await globalThis.chrome.runtime.sendMessage(pick);
    await globalThis.chrome.runtime.sendMessage({ type: "disarm_refresh" });
    return { js, file, gone };
  });
  assert.equal(unsafeArm.gone.outcome, "failed");
  assert.equal(unsafeArm.gone.browserCopyKept, false, "a removed browser download is not kept");
  assert.equal(unsafeArm.js.openedTab, false, "arm_refresh must refuse javascript: referrer");
  assert.equal(unsafeArm.file.openedTab, false, "arm_refresh must refuse file: referrer");
  assert.ok(unsafeArm.js.referrerError && unsafeArm.file.referrerError);
  await lgPage.close();

  // Verify the 3 accepted LinkGrabber items are actually persisted as Paused in daemon SQLite.
  const { stdout: listJson } = await execFileAsync(downdeckBin, ["--portable", portableDir, "list", "--json"]);
  const parsedList = JSON.parse(listJson);
  const listed = Array.isArray(parsedList) ? parsedList : (parsedList.items ?? []);
  const pausedNames = listed.filter((r) => r.state === "Paused").map((r) => r.filename);
  for (const name of ["archive-001.zip", "part_001.zip", "part_002.zip"]) {
    assert.ok(pausedNames.includes(name), `Expected ${name} in Paused daemon list, got: ${pausedNames}`);
  }
  const publicArchiveId = listed.find((r) => r.filename === "archive-001.zip")?.id;
  assert.ok(publicArchiveId, "Expected id for LinkGrabber-enqueued archive-001.zip");

  // 3. Smart Refresh loopback flow (`403 -> AwaitingRefresh -> 409 -> block0_blake3` SHA-256).
  const { stdout: addExpOut } = await execFileAsync(downdeckBin, [
    "--portable",
    portableDir,
    "add",
    `http://127.0.0.1:${port}/expiring.bin?tok=expired`,
    "--dir",
    dlDir,
    "--filename",
    "expiring.bin",
    "--allow-private-network",
    "--json",
  ]);
  const addExpRaw = JSON.parse(addExpOut);
  const expId = (Array.isArray(addExpRaw) ? addExpRaw[0] : addExpRaw).id;

  let state = "";
  for (let i = 0; i < 60; i++) {
    const { stdout: detailOut } = await execFileAsync(downdeckBin, ["--portable", portableDir, "status", expId, "--json"]);
    const detail = JSON.parse(detailOut);
    state = detail.summary?.state ?? detail.state ?? "";
    if (state === "AwaitingRefresh" || state === "Failed") break;
    await new Promise((r) => setTimeout(r, 200));
  }
  assert.equal(state, "AwaitingRefresh", `expected AwaitingRefresh, got ${state}`);

  // 3b. Exercise `refresh` RPC through the REAL browser `connectNative` port:
  //     - loopback 127.0.0.1 SSRF MUST be rejected for a normal (non-private) download
  //     - javascript: & file: referrers MUST be rejected by validate_refresh()
  const nativeRefreshChecks = await sw.evaluate(
    async ({ publicId, expIdArg, mockPort }) => {
      const call = (rid, payload) =>
        new Promise((res, rej) => {
          const p = globalThis.chrome.runtime.connectNative("io.github.mfayize.downdeck.native_host");
          const timer = setTimeout(() => rej(new Error("refresh timeout")), 5000);
          p.onMessage.addListener((m) => {
            clearTimeout(timer);
            p.disconnect();
            res(m);
          });
          p.onDisconnect.addListener(() => {
            clearTimeout(timer);
            rej(new Error(globalThis.chrome.runtime.lastError?.message ?? "disconnected"));
          });
          p.postMessage({ v: 1, rid, op: "refresh", ...payload });
        });
      const ssrf = await call(301, {
        id: publicId,
        new_url: `http://127.0.0.1:${mockPort}/expiring.bin?tok=good`,
        consent: { cookies: false, authorization: false },
      });
      const jsRef = await call(302, {
        id: expIdArg,
        new_url: "https://cdn.example.com/expiring.bin?tok=good",
        referrer: "javascript:alert(1)",
        consent: { cookies: false, authorization: false },
      });
      const fileRef = await call(303, {
        id: expIdArg,
        new_url: "https://cdn.example.com/expiring.bin?tok=good",
        referrer: "file:///etc/passwd",
        consent: { cookies: false, authorization: false },
      });
      return { ssrf, jsRef, fileRef };
    },
    { publicId: publicArchiveId, expIdArg: expId, mockPort: port },
  );
  assert.equal(nativeRefreshChecks.ssrf.ok, false, "native refresh must reject 127.0.0.1 SSRF on normal downloads");
  assert.equal(nativeRefreshChecks.ssrf.error?.daemon_code, "SsrfBlocked");
  assert.equal(nativeRefreshChecks.jsRef.ok, false, "native refresh must reject javascript: referrer");
  assert.equal(nativeRefreshChecks.jsRef.error?.code, "unsupported_scheme");
  assert.equal(nativeRefreshChecks.fileRef.ok, false, "native refresh must reject file: referrer");
  assert.equal(nativeRefreshChecks.fileRef.error?.code, "unsupported_scheme");

  // Wrong-file refresh MUST return 409 mismatch leaving partial untouched.
  let wrongFailed = false;
  try {
    await execFileAsync(downdeckBin, [
      "--portable",
      portableDir,
      "refresh",
      expId,
      `http://127.0.0.1:${port}/expiring.bin?tok=wrong`,
      "--json",
    ]);
  } catch {
    wrongFailed = true;
  }
  assert.equal(wrongFailed, true, "wrong-file refresh must be rejected (409)");

  // Valid refresh MUST resume and complete bit-exact.
  const { stdout: refreshStdout } = await execFileAsync(downdeckBin, [
    "--portable",
    portableDir,
    "refresh",
    expId,
    `http://127.0.0.1:${port}/expiring.bin?tok=good`,
    "--json",
  ]);
  const refreshOut = JSON.parse(refreshStdout);
  assert.equal(
    refreshOut.verified_by ?? refreshOut.verifiedBy,
    "block0_blake3",
    `expected block0_blake3 verification, got: ${JSON.stringify(refreshOut)}`,
  );
  assert.ok(
    await waitForDaemonFile(join(dlDir, "expiring.bin"), GOOD_SHA, 12_000),
    "refreshed expiring.bin did not match GOOD_SHA",
  );

  // 4. Active batch enqueue completes bit-exact.
  const { stdout: b1Out } = await execFileAsync(downdeckBin, [
    "--portable",
    portableDir,
    "add",
    `http://127.0.0.1:${port}/batch-1.bin`,
    "--dir",
    dlDir,
    "--filename",
    "batch-1.bin",
    "--allow-private-network",
    "--json",
  ]);
  const b1 = Array.isArray(JSON.parse(b1Out)) ? JSON.parse(b1Out)[0] : JSON.parse(b1Out);
  assert.ok(b1.id);
  assert.ok(
    await waitForDaemonFile(join(dlDir, "batch-1.bin"), SMALL_SHA, 8_000),
    "batch-1.bin did not match SMALL_SHA",
  );

  // 5. Measure live native-host `status` latency from browser worker.
  const hostLatency = await sw.evaluate(async () => {
    const t0 = performance.now();
    const reply = await new Promise((res, rej) => {
      const portObj = globalThis.chrome.runtime.connectNative("io.github.mfayize.downdeck.native_host");
      const timer = setTimeout(() => rej(new Error("timeout")), 5000);
      portObj.onMessage.addListener((m) => {
        clearTimeout(timer);
        portObj.disconnect();
        res(m);
      });
      portObj.postMessage({ v: 1, rid: 1, op: "status" });
    });
    return { ok: reply.ok, ms: Number((performance.now() - t0).toFixed(2)) };
  });
  assert.equal(hostLatency.ok, true);

  console.log(
    JSON.stringify({
      browser: BROWSER_ARG,
      executable: BROWSER_EXE ?? "playwright-chromium",
      popupColdMs,
      popupPaintMs,
      linkGrabberUi: { accepted: 3, rejected: 1, startPausedVerified: true, keyDeleted: true },
      filter5k: filterStats,
      send5kFrameSerialize: send5k,
      nativeRefreshSecurity: {
        ssrfRejected: nativeRefreshChecks.ssrf.error?.code ?? "rejected",
        jsRefRejected: nativeRefreshChecks.jsRef.error?.code ?? "rejected",
        fileRefRejected: nativeRefreshChecks.fileRef.error?.code ?? "rejected",
        armRefreshBlockedUnsafeRefs: true,
      },
      smartRefreshWrong409: wrongFailed,
      smartRefreshVerifiedBy: refreshOut.verified_by ?? refreshOut.verifiedBy ?? "ok",
      smartRefreshShaMatch: true,
      batchActiveShaMatch: true,
      nativeStatusMs: hostLatency.ms,
      result: "PASS",
    }),
  );
} catch (err) {
  console.error(err);
  exitCode = 1;
} finally {
  if (daemonProc) {
    try {
      daemonProc.kill("SIGKILL");
    } catch {
      // already exited
    }
  }
  if (ctx) {
    await Promise.race([
      ctx.close().catch(() => {}),
      new Promise((r) => setTimeout(r, 4_000)),
    ]);
  }
  if (installed) {
    execFileSync(downdeckBin, uninstallArgs, { stdio: "ignore" });
    assert.equal(installExists(), hadStateBefore, "uninstall must restore prior native host state");
  }
  rmSync(tmp, { recursive: true, force: true });
  server.closeAllConnections?.();
  server.close();
  process.exit(exitCode);
}
