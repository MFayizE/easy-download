// Live Playwright Chromium E2E test for Phase 4 Milestone 4.5 (`tasks.md` item `5.1`):
//   1. Stream Sniffer + DRM Fail-Closed UI:
//      - Verifies closed native-host `inspect_stream` RPC rejects loopback SSRF (`127.0.0.1`).
//      - Seeds clean HLS `.m3u8`, FairPlay `#EXT-X-SESSION-KEY` `.m3u8`, and Widevine DASH `.mpd`
//        into `chrome.storage.session` (`downdeck_streams_v1`), opens the real `popup.html`, asserts
//        FairPlay & Widevine render `DRM — Unsupported` with ZERO `Send` CTA, asserts clean
//        HLS keeps its `Send` CTA, and confirms `send_stream` refuses DRM streams fail-closed.
//   2. LinkGrabber v2 Nested Packages & Gallery Pagination Helper:
//      - Opens the real `linkgrabber.html#<key>` Svelte UI with multi-domain / multi-type /
//        paginated links (`?page=2`, `?page=3`).
//      - Exercises `domain`, `preset`, and `regex` grouping + per-package `Select all` / `Clear`
//        + collapse toggle (`aria-expanded`).
//      - Confirms gallery pagination buttons (`Open Page 2`, `Open Page 3`) appear strictly from
//        captured links with ZERO background `fetch()` requests to pagination URLs.
//
// Run from apps/extension:
//   node e2e/m45-e2e.mjs chromium

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdtempSync,
  mkdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "@playwright/test";
import { closeWelcomePage } from "./welcome.mjs";

const IS_WIN = process.platform === "win32";
const BROWSER_ARG = (process.argv[2] ?? (IS_WIN ? "edge" : "chromium")).toLowerCase();
const EXT_DIR = resolve(".output/chrome-mv3-dev");
const REPO_ROOT = resolve("../..");
const BIN_DIR = process.env.DOWNDECK_BIN_DIR
  ? resolve(process.env.DOWNDECK_BIN_DIR)
  : join(REPO_ROOT, "target", "debug");
const EXT = IS_WIN ? ".exe" : "";

for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
  assert.ok(existsSync(join(BIN_DIR, `${bin}${EXT}`)), `Missing ${bin}${EXT} in ${BIN_DIR}`);
}
assert.ok(existsSync(join(EXT_DIR, "popup.html")), "Run `npm run build:chrome:dev` first");
assert.ok(existsSync(join(EXT_DIR, "linkgrabber.html")), "Run `npm run build:chrome:dev` first");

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

const HOST_NAME = "io.github.mfayize.downdeck.native_host";

function startLoopbackProbeServer() {
  const hits = [];
  const server = http.createServer((req, res) => {
    hits.push(`${req.method} ${req.url}`);
    res.writeHead(200, { "Content-Type": "application/vnd.apple.mpegurl" });
    res.end("#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:6.0,\nseg0.ts\n#EXT-X-ENDLIST\n");
  });
  return new Promise((resolvePromise) => {
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolvePromise({ server, port: addr.port, hits });
    });
  });
}

async function main() {
  const workDir = mkdtempSync(join(tmpdir(), "downdeck-m45-e2e-"));
  const portableDir = join(workDir, "portable");
  const profileDir = join(workDir, "profile");
  mkdirSync(portableDir, { recursive: true });
  mkdirSync(profileDir, { recursive: true });
  writeFileSync(join(portableDir, ".portable"), "");
  for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
    copyFileSync(join(BIN_DIR, `${bin}${EXT}`), join(portableDir, `${bin}${EXT}`));
  }

  const downdeckBin = join(portableDir, `downdeck${EXT}`);
  const daemonBin = join(portableDir, `downdeck-daemon${EXT}`);

  const regKey = IS_WIN
    ? BROWSER_ARG === "edge"
      ? `HKCU\\Software\\Microsoft\\Edge\\NativeMessagingHosts\\${HOST_NAME}`
      : BROWSER_ARG === "chromium"
        ? `HKCU\\Software\\Chromium\\NativeMessagingHosts\\${HOST_NAME}`
        : `HKCU\\Software\\Google\\Chrome\\NativeMessagingHosts\\${HOST_NAME}`
    : "";

  const manifestDirOverride =
    process.env.DOWNDECK_NATIVE_MANIFEST_DIR ||
    (!IS_WIN ? join(profileDir, "NativeMessagingHosts") : "");
  const unixManifestPath = IS_WIN
    ? ""
    : manifestDirOverride
      ? join(manifestDirOverride, `${HOST_NAME}.json`)
      : process.platform === "darwin"
        ? join(homedir(), `Library/Application Support/Chromium/NativeMessagingHosts/${HOST_NAME}.json`)
        : join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), `chromium/NativeMessagingHosts/${HOST_NAME}.json`);

  const hadStateBefore = IS_WIN
    ? (() => {
        try {
          execFileSync("reg.exe", ["query", regKey], { stdio: "ignore" });
          return true;
        } catch {
          return false;
        }
      })()
    : existsSync(unixManifestPath);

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

  const { server, port, hits } = await startLoopbackProbeServer();
  const daemon = spawn(daemonBin, ["--portable", portableDir], {
    stdio: "ignore",
    detached: false,
  });
  let installed = false;
  let context;
  const startedAt = Date.now();

  try {
    execFileSync(downdeckBin, installArgs, { stdio: "ignore" });
    installed = true;

    const deadline = Date.now() + 8_000;
    while (Date.now() < deadline) {
      try {
        execFileSync(downdeckBin, ["--portable", portableDir, "status"], { stdio: "ignore" });
        break;
      } catch {
        await new Promise((r) => setTimeout(r, 100));
      }
    }

    const launchArgs = [
      `--disable-extensions-except=${EXT_DIR}`,
      `--load-extension=${EXT_DIR}`,
      "--headless=new",
      "--no-first-run",
      "--no-default-browser-check",
      "--no-sandbox",
      "--disable-dev-shm-usage",
    ];
    context = await chromium.launchPersistentContext(profileDir, {
      headless: false,
      executablePath: resolveBrowserExe(),
      args: launchArgs,
    });

    let [sw] = context.serviceWorkers();
    if (!sw) sw = await context.waitForEvent("serviceworker", { timeout: 10_000 });
    const extId = new URL(sw.url()).host;
    await closeWelcomePage(context);

    // 1. Verify native host `inspect_stream` rejects loopback SSRF (`127.0.0.1`).
    // The same holds for `enqueue_stream` (Phase 7).
    const refusedByHost = (op) => sw.evaluate(
      async ({ hostName, p, op }) => {
        return await new Promise((resolvePromise, rejectPromise) => {
          const portObj = globalThis.chrome.runtime.connectNative(hostName);
          const timer = setTimeout(() => {
            portObj.disconnect();
            rejectPromise(new Error(`${op} timeout`));
          }, 8_000);
          portObj.onMessage.addListener((msg) => {
            clearTimeout(timer);
            portObj.disconnect();
            resolvePromise(msg);
          });
          portObj.onDisconnect.addListener(() => {
            clearTimeout(timer);
            rejectPromise(new Error(globalThis.chrome.runtime.lastError?.message ?? "disconnected"));
          });
          portObj.postMessage({
            v: 1,
            rid: 401,
            op,
            url: `http://127.0.0.1:${p}/master.m3u8`,
            referrer: null,
            headers: null,
            consent: { cookies: false, authorization: false },
          });
        });
      },
      { hostName: HOST_NAME, p: port, op },
    );
    for (const op of ["inspect_stream", "enqueue_stream"]) {
      const ssrfResult = await refusedByHost(op);
      assert.equal(ssrfResult.ok, false, `expected loopback SSRF rejection, got ${JSON.stringify(ssrfResult)}`);
      assert.equal(ssrfResult.error.daemon_code, "SsrfBlocked", JSON.stringify(ssrfResult));
    }
    assert.equal(hits.length, 0, "SSRF guard must prevent hitting 127.0.0.1 mock server");

    // 2. Open popupPage first so its tabId IS the active tab when `popup.html` loads.
    const popupPage = await context.newPage();
    await popupPage.goto(`chrome-extension://${extId}/popup.html`);
    // Going to another page drops the tab's streams, and that is stored within 200 ms. The entries
    // are therefore written afterwards, and the popup is reloaded at the same address.
    await popupPage.waitForTimeout(600);
    const activeTabId = await sw.evaluate(async () => {
      const tabs = await globalThis.chrome.tabs.query({ active: true, currentWindow: true });
      return tabs[0]?.id ?? -1;
    });
    assert.ok(activeTabId >= 0, "expected active tab id");

    await sw.evaluate(async (tid) => {
      const now = Date.now();
      await globalThis.chrome.storage.session.set({
        downdeck_streams_v1: {
          entries: [
            {
              id: "clean-hls",
              tabId: tid,
              url: "https://cdn.example/video/clean.m3u8",
              host: "cdn.example",
              label: "clean.m3u8",
              kind: "hls",
              contentType: "application/vnd.apple.mpegurl",
              seenAt: now,
              inspection: {
                supported: true,
                drm: false,
                variants: [
                  { id: 0, height: 720, bandwidth: 2500000, supported: true },
                  { id: 1, height: 1080, bandwidth: 5000000, supported: true },
                ],
                audio: [],
              },
            },
            {
              id: "fp-hls",
              tabId: tid,
              url: "https://drm.example/fairplay/master.m3u8",
              host: "drm.example",
              label: "fairplay-master.m3u8",
              kind: "hls",
              contentType: "application/vnd.apple.mpegurl",
              seenAt: now - 10,
              inspection: {
                supported: false,
                drm: true,
                reason: "FairPlay key URI",
                variants: [],
                audio: [],
              },
            },
            {
              id: "wv-dash",
              tabId: tid,
              url: "https://drm.example/widevine/manifest.mpd",
              host: "drm.example",
              label: "widevine-manifest.mpd",
              kind: "dash",
              contentType: "application/dash+xml",
              seenAt: now - 20,
              inspection: {
                supported: false,
                drm: true,
                reason: "DASH ContentProtection",
                variants: [],
                audio: [],
              },
            },
          ],
        },
      });
    }, activeTabId);

    await popupPage.reload();
    await popupPage.getByText("Videos on this page").waitFor({ timeout: 5_000 });
    await popupPage.getByTitle("FairPlay key URI").waitFor({ timeout: 5_000 });
    await popupPage.getByTitle("DASH ContentProtection").waitFor({ timeout: 5_000 });
    assert.equal(await popupPage.getByText("DRM — Unsupported").count(), 2);

    const streamRows = await popupPage.locator(".stream-row").all();
    assert.equal(streamRows.length, 3, "expected 3 detected stream rows");
    for (const row of streamRows) {
      const text = await row.innerText();
      const sendButtons = await row.getByRole("button", { name: "Download" }).count();
      if (text.includes("DRM — Unsupported")) {
        assert.equal(sendButtons, 0, `DRM row MUST have ZERO Download CTA: ${text}`);
      } else {
        assert.equal(sendButtons, 1, `Clean HLS row MUST have a Download CTA: ${text}`);
      }
    }

    // Confirm background `send_stream` refuses DRM fail-closed even if invoked directly.
    const drmSend = await popupPage.evaluate(async (tid) => {
      return await globalThis.chrome.runtime.sendMessage({
        type: "send_stream",
        tabId: tid,
        url: "https://drm.example/fairplay/master.m3u8",
      });
    }, activeTabId);
    assert.equal(drmSend.ok, false);
    assert.equal(drmSend.error, "refused");

    // 3. LinkGrabber v2 Nested Packages + Gallery Pagination Helper (zero background fetches!).
    const captureKey = "downdeck_grab_m45e2e0123456789abcdef01";
    await sw.evaluate(
      async ({ key, p }) => {
        await globalThis.chrome.storage.session.set({
          [key]: {
            pageUrl: `http://127.0.0.1:${p}/gallery?page=1`,
            pageTitle: "M4.5 Gallery",
            capturedAt: Date.now(),
            mode: "page",
            truncated: false,
            links: [
              { url: "https://alpha.example/season_01_ep01.mp4", text: "Episode 1", tag: "a" },
              { url: "https://alpha.example/season_01_ep02.mp4", text: "Episode 2", tag: "a" },
              { url: "https://beta.example/bundle.zip", text: "Bundle", tag: "a" },
              { url: `http://127.0.0.1:${p}/gallery?page=2`, text: "Page 2", tag: "a" },
              { url: `http://127.0.0.1:${p}/gallery?page=3`, text: "Page 3", tag: "a" },
            ],
          },
        });
      },
      { key: captureKey, p: port },
    );

    const lgPage = await context.newPage();
    await lgPage.goto(`chrome-extension://${extId}/linkgrabber.html#${captureKey}`);
    await lgPage.getByText("Open Page 2").waitFor({ timeout: 5_000 });
    await lgPage.getByText("Open Page 3").waitFor({ timeout: 5_000 });

    // Switch package grouping: domain -> preset -> regex.
    const groupSel = lgPage.getByLabel("Group the links");
    await groupSel.selectOption("domain");
    await lgPage.locator(".pkg-toggle", { hasText: "alpha.example" }).waitFor({ timeout: 3_000 });
    const toggleBtn = lgPage.locator(".pkg-toggle").first();
    assert.equal(await toggleBtn.getAttribute("aria-expanded"), "true");
    await toggleBtn.click();
    assert.equal(await toggleBtn.getAttribute("aria-expanded"), "false");
    await toggleBtn.click();
    assert.equal(await toggleBtn.getAttribute("aria-expanded"), "true");

    // Per-package Select all -> Clear.
    const firstCard = lgPage.locator(".pkg").first();
    await firstCard.getByRole("button", { name: "Select all" }).click();
    const selBadgeText = await lgPage.locator(".selected-count").innerText();
    assert.match(selBadgeText, /^[1-9]\d* selected$/);
    await firstCard.getByRole("button", { name: "Clear" }).click();
    assert.equal(await lgPage.locator(".selected-count").innerText(), "0 selected");

    await groupSel.selectOption("preset");
    await lgPage.locator(".pkg").first().waitFor({ timeout: 3_000 });
    const presetCount = await lgPage.locator(".pkg").count();
    assert.ok(presetCount >= 2, `expected >= 2 preset packages, got ${presetCount}`);

    await groupSel.selectOption("regex");
    await lgPage.getByLabel("Regular expression for the groups").fill("^(season_\\d+)");
    await lgPage.locator(".pkg-toggle strong", { hasText: "season_01" }).waitFor({ timeout: 3_000 });

    // Zero automatic background fetches to ?page=2 or ?page=3.
    assert.equal(hits.length, 0, `expected zero background pagination fetches, got ${JSON.stringify(hits)}`);

    console.log(
      JSON.stringify({
        ok: true,
        browser: BROWSER_ARG,
        duration_ms: Date.now() - startedAt,
        ssrf_inspect_stream_rejected: true,
        drm_fairplay_no_cta: true,
        drm_widevine_no_cta: true,
        drm_send_stream_refused: true,
        clean_hls_has_send_cta: true,
        nested_packages_modes: ["domain", "preset", "regex"],
        pagination_detected_pages: [2, 3],
        background_fetches: hits.length,
      }),
    );
  } finally {
    if (context) await context.close().catch(() => {});
    daemon.kill();
    server.close();
    if (installed && !hadStateBefore) {
      try {
        execFileSync(downdeckBin, uninstallArgs, { stdio: "ignore" });
      } catch {
        // best-effort cleanup
      }
    }
    rmSync(workDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
