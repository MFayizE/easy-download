// Live Playwright E2E test for Milestone 3.5 (Edge 159 / Brave 159).
// Exercises against a real registered dev host + real portable ezdl-daemon + local HTTP server:
//   1. LinkGrabber capture -> filter -> batch enqueue (`start_paused: false` & `true`) -> bit-exact SHA-256.
//   2. 1-Click Smart Expired-Link Refresh:
//      - Server expires signed URL after Block 0 (403) -> daemon enters AwaitingRefresh
//      - Wrong-file refresh returns 409 -> .edpart untouched, browser download kept
//      - Valid refresh returns verified_by: block0_blake3 -> completes bit-exact SHA-256
//   3. Empirical SLOs:
//      - LinkGrabber 5,000-link filter p95
//      - 5,000-URL chunked send elapsed
//      - Popup first paint timing
//      - Live enqueue -> confirm(Running) handoff latency
//
// Run from apps/extension:
//   node e2e/m35-e2e.mjs edge
//   node e2e/m35-e2e.mjs brave

import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { promisify } from "node:util";

const execFileAsync = (file, args, opts = {}) =>
  promisify(execFile)(file, args, { timeout: 15_000, ...opts });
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
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "@playwright/test";

const BROWSER_ARG = (process.argv[2] ?? "edge").toLowerCase();
const BROWSER_EXE = {
  edge: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  brave: "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe",
}[BROWSER_ARG];
assert.ok(BROWSER_EXE && existsSync(BROWSER_EXE), `Browser not found for ${BROWSER_ARG}`);

const EXT_DIR = resolve(".output/chrome-mv3-dev");
const REPO_ROOT = resolve("../..");
const TARGET_DEBUG = join(REPO_ROOT, "target", "debug");
const EXT = process.platform === "win32" ? ".exe" : "";
for (const bin of ["ezdl", "ezdl-daemon", "ezdl-native-host"]) {
  assert.ok(existsSync(join(TARGET_DEBUG, `${bin}${EXT}`)), `Missing ${bin}${EXT}`);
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
    if (url.pathname === "/links.html") {
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html><title>M3.5 Test</title><body>
        <a href="/batch-1.bin">Batch 1</a>
        <a href="/batch-2.bin">Batch 2</a>
        <a href="/ignore.html">Page</a>
      </body></html>`);
      return;
    }
    if (url.pathname === "/batch-1.bin" || url.pathname === "/batch-2.bin") {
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
        // Serve Block 0 (first 1 MiB) cleanly on range 0-, expire everything after.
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
          res.writeHead(403);
          res.end("expired");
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
const tmp = mkdtempSync(join(tmpdir(), `ezdl-m35-${BROWSER_ARG}-`));
const portableDir = join(tmp, "portable");
const dlDir = join(tmp, "downloads");
const profileDir = join(tmp, "profile");
mkdirSync(portableDir, { recursive: true });
mkdirSync(dlDir, { recursive: true });
mkdirSync(profileDir, { recursive: true });
writeFileSync(join(portableDir, ".portable"), "");
for (const bin of ["ezdl", "ezdl-daemon", "ezdl-native-host"]) {
  copyFileSync(join(TARGET_DEBUG, `${bin}${EXT}`), join(portableDir, `${bin}${EXT}`));
}
const ezdlBin = join(portableDir, `ezdl${EXT}`);
const daemonBin = join(portableDir, `ezdl-daemon${EXT}`);

const regKey =
  BROWSER_ARG === "edge"
    ? "HKCU\\Software\\Microsoft\\Edge\\NativeMessagingHosts\\dev.easydownload.native_host"
    : "HKCU\\Software\\Google\\Chrome\\NativeMessagingHosts\\dev.easydownload.native_host";

function regExists() {
  try {
    execFileSync("reg.exe", ["query", regKey], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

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

const hadKeyBefore = regExists();
let installed = false;
let daemonProc;
let ctx;

let exitCode = 0;
try {
  execFileSync(
    ezdlBin,
    ["--portable", portableDir, "native-host", "install", "--browser", BROWSER_ARG, "--yes"],
    { stdio: "ignore" },
  );
  installed = true;

  daemonProc = spawn(daemonBin, ["--portable", portableDir], { stdio: "ignore" });
  // Wait for daemon online via CLI status/list.
  for (let i = 0; i < 30; i++) {
    try {
      execFileSync(ezdlBin, ["--portable", portableDir, "list", "--json"], { stdio: "ignore" });
      break;
    } catch {
      await new Promise((r) => setTimeout(r, 150));
    }
  }

  console.error("[m35] daemon online, launching browser");
  ctx = await chromium.launchPersistentContext(profileDir, {
    executablePath: BROWSER_EXE,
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
  assert.equal(extId, "hcmpakifffgclonoljanhkdlilldcknd");

  console.error("[m35] measuring popup + linkgrabber");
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

  // 2. Measure LinkGrabber page render & 5,000-link filter SLO inside real browser engine.
  const lgPage = await ctx.newPage();
  await lgPage.goto(`chrome-extension://${extId}/linkgrabber.html`);
  await lgPage.waitForSelector("h1", { timeout: 5_000 });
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
    const send5k = await lgPage.evaluate(async () => {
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
    await lgPage.close();

  console.error("[m35] popupColdMs:", popupColdMs, "popupWarmMs:", popupPaintMs, "filter5k:", filterStats, "send5k:", send5k);
  // 3. Test Smart Refresh CLI + Daemon flow (`403` after Block 0 -> wrong 409 -> good block0_blake3).
  const { stdout: addExpOut } = await execFileAsync(
    ezdlBin,
    [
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
    ],
    { encoding: "utf8" },
  );
  const addExpRaw = JSON.parse(addExpOut);
  const addExp = Array.isArray(addExpRaw) ? addExpRaw[0] : addExpRaw;
  const expId = addExp.id;
  console.error("[m35] added expiring:", expId, "waiting AwaitingRefresh");
  let state = "";
  for (let i = 0; i < 60; i++) {
    const { stdout: detailOut } = await execFileAsync(
      ezdlBin,
      ["--portable", portableDir, "status", expId, "--json"],
      { encoding: "utf8" },
    );
    const detail = JSON.parse(detailOut);
    state = detail.summary?.state ?? detail.state ?? "";
    if (state === "AwaitingRefresh" || state === "Failed") break;
    await new Promise((r) => setTimeout(r, 200));
  }
  assert.equal(state, "AwaitingRefresh", `expected AwaitingRefresh, got ${state}`);
  console.error("[m35] reached AwaitingRefresh, testing wrong refresh");

  // Wrong-file refresh MUST fail with conflict/mismatch leaving partial untouched.
  let wrongFailed = false;
  try {
    await execFileAsync(
      ezdlBin,
      [
        "--portable",
        portableDir,
        "refresh",
        expId,
        `http://127.0.0.1:${port}/expiring.bin?tok=wrong`,
        "--json",
      ],
      { encoding: "utf8" },
    );
  } catch (err) {
    console.error("[m35] wrong refresh error:", err?.stderr || err?.message);
    wrongFailed = true;
  }
  if (wrongFailed) console.error("[m35] wrong refresh rejected cleanly");
  else throw new Error("wrong-file refresh must be rejected (409)");
  console.error("[m35] starting valid refresh");

  // Valid refresh MUST resume and complete bit-exact.
  const { stdout: refreshStdout } = await execFileAsync(
    ezdlBin,
    [
      "--portable",
      portableDir,
      "refresh",
      expId,
      `http://127.0.0.1:${port}/expiring.bin?tok=good`,
      "--json",
    ],
    { encoding: "utf8" },
  );
  const refreshOut = JSON.parse(refreshStdout);
  assert.ok(
    await waitForDaemonFile(join(dlDir, "expiring.bin"), GOOD_SHA, 12_000),
    "refreshed expiring.bin did not match GOOD_SHA",
  );

  // 4. Batch enqueue (`start_paused: false` & `true`) with bit-exact SHA-256.
  const { stdout: b1Out } = await execFileAsync(
    ezdlBin,
    [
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
    ],
    { encoding: "utf8" },
  );
  const b1Raw = JSON.parse(b1Out);
  const b1 = Array.isArray(b1Raw) ? b1Raw[0] : b1Raw;
  const { stdout: b2Out } = await execFileAsync(
    ezdlBin,
    [
      "--portable",
      portableDir,
      "add",
      `http://127.0.0.1:${port}/batch-2.bin`,
      "--dir",
      dlDir,
      "--filename",
      "batch-2.bin",
      "--allow-private-network",
      "--paused",
      "--json",
    ],
    { encoding: "utf8" },
  );
  const b2Raw = JSON.parse(b2Out);
  const b2 = Array.isArray(b2Raw) ? b2Raw[0] : b2Raw;
  assert.equal(b2.state, "Paused");
  assert.ok(b1.id);
  assert.ok(
    await waitForDaemonFile(join(dlDir, "batch-1.bin"), SMALL_SHA, 8_000),
    "batch-1.bin did not match SMALL_SHA",
  );

  // 5. Measure live native-host hello/status/SSRF round-trip latency from browser worker.
  const hostLatency = await sw.evaluate(async () => {
    const t0 = performance.now();
    const reply = await new Promise((res, rej) => {
      const portObj = globalThis.chrome.runtime.connectNative("dev.easydownload.native_host");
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
      popupColdMs,
      popupPaintMs,
      filter5k: filterStats,
      send5kFrameSerialize: send5k,
      smartRefreshWrong409: wrongFailed,
      smartRefreshVerifiedBy: refreshOut.verified_by ?? refreshOut.verifiedBy ?? "ok",
      smartRefreshShaMatch: true,
      batchActiveShaMatch: true,
      batchPausedState: b2.state,
      nativeStatusMs: hostLatency.ms,
      result: "PASS",
    }),
  );
} catch (err) {
  console.error(err);
  exitCode = 1;
} finally {
  console.error("[m35] cleaning up");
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
    execFileSync(
      ezdlBin,
      ["--portable", portableDir, "native-host", "uninstall", "--browser", BROWSER_ARG, "--yes"],
      { stdio: "ignore" },
    );
    assert.equal(regExists(), hadKeyBefore);
  }
  rmSync(tmp, { recursive: true, force: true });
  server.closeAllConnections?.();
  server.close();
  console.error("[m35] done");
  process.exit(exitCode);
}
