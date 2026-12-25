// Live Chromium E2E test for Phase 7 Milestone 7.2 (`tasks.md` item `2.8`): badge, shortcut, picker.
//
// The real extension runs with a scripted native port, because the real daemon refuses the
// loopback addresses a test site would have; `m45-e2e.mjs` covers the real host and daemon.
//   1. The badge shows the stream count of the active tab and follows tab changes.
//   2. `open-stream-picker` is registered with `Alt+Shift+V` and opens the picker.
//   3. The picker fills from `inspect_stream`, sends one closed `enqueue_stream` frame, and the
//      extension requests nothing from the site.
//   4. A DRM stream has no download button.
//
// Run from apps/extension:
//   node e2e/m72-e2e.mjs

import assert from "node:assert/strict";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "@playwright/test";
import { closeWelcomePage } from "./welcome.mjs";

const EXT_DIR = resolve(".output/chrome-mv3-dev");
assert.ok(existsSync(join(EXT_DIR, "popup.html")), "Run `npm run build:chrome:dev` first");

const profileDir = mkdtempSync(join(tmpdir(), "downdeck-m72-e2e-"));
const hits = [];
const site = http.createServer((req, res) => {
  hits.push(`${req.method} ${req.url}`);
  res.writeHead(200, { "Content-Type": "text/html" });
  res.end("<title>Site</title>");
});
await new Promise((r) => site.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${site.address().port}`;

let context;
try {
  context = await chromium.launchPersistentContext(profileDir, {
    headless: false,
    ...(process.env.DOWNDECK_E2E_BROWSER ? { executablePath: process.env.DOWNDECK_E2E_BROWSER } : {}),
    args: [
      `--disable-extensions-except=${EXT_DIR}`,
      `--load-extension=${EXT_DIR}`,
      "--headless=new",
      "--no-first-run",
      "--no-default-browser-check",
      "--no-sandbox",
      "--disable-dev-shm-usage",
    ],
  });
  let [sw] = context.serviceWorkers();
  if (!sw) sw = await context.waitForEvent("serviceworker", { timeout: 10_000 });
  const extId = new URL(sw.url()).host;
  await closeWelcomePage(context);

  // The scripted application: records every frame and answers as the current host does.
  await sw.evaluate((site) => {
    globalThis.frames = [];
    globalThis.chrome.runtime.connectNative = () => {
      let listener = () => {};
      return {
        postMessage(msg) {
          globalThis.frames.push(msg);
          const answers = {
            hello: { host_version: "0.1.0", daemon: { state: "online", version: "0.1.0" } },
            status: { active_downloads: 0, queued: 0, global_bps: 0, awaiting_refresh: 0 },
            inspect_stream:
              msg.url === `${site}/drm.m3u8`
                ? { supported: false, reason: "protected", kind: "unknown", drm_status: "drm_unsupported", variants: [], audio: [] }
                : {
                    supported: true,
                    kind: "hls",
                    drm_status: "clear",
                    variants: [
                      { id: 0, height: 1080, bandwidth: 5000000, supported: true },
                      { id: 1, height: 720, bandwidth: 2500000, supported: true },
                    ],
                    audio: [
                      { id: 0, name: "Deutsch", language: "de", default: false },
                      { id: 1, name: "<b>English</b>", language: "en", default: true },
                    ],
                    duration_ms: 61000,
                  },
            enqueue_stream: { id: "0190a3f2-7b1c-7d2e-9a4b-000000000001", state: "Queued", dropped_headers: 0 },
          };
          setTimeout(() => listener({ v: 1, rid: msg.rid, ok: true, ...answers[msg.op] }), 5);
        },
        disconnect() {},
        onMessage: { addListener: (fn) => (listener = fn) },
        onDisconnect: { addListener() {} },
      };
    };
  }, origin);
  const badge = () => sw.evaluate(() => globalThis.chrome.action.getBadgeText({}));
  const badgeIs = async (expected, what) => {
    const deadline = Date.now() + 8_000;
    let last;
    while (Date.now() < deadline) {
      last = await badge();
      if (last === expected) return;
      await new Promise((r) => setTimeout(r, 50));
    }
    assert.fail(`${what}: badge is ${JSON.stringify(last)}, expected ${JSON.stringify(expected)}`);
  };
  const activeTab = () =>
    sw.evaluate(async () => {
      const [tab] = await globalThis.chrome.tabs.query({ active: true, lastFocusedWindow: true });
      return tab?.id ?? -1;
    });

  // At the installation no application answered, which the badge shows as "!". The popup asks again.
  await badgeIs("!", "no application at the installation");
  const popup = await context.newPage();
  await popup.goto(`chrome-extension://${extId}/popup.html`);
  await badgeIs("", "the application answers");
  await popup.close();

  // 1. Badge.
  const empty = await context.newPage();
  await empty.goto(`${origin}/empty`);
  const video = await context.newPage();
  await video.goto(`${origin}/video`);
  const videoTab = await activeTab();
  assert.ok(videoTab >= 0);
  await sw.evaluate(
    async ({ tabId, site }) => {
      const entry = (name) => ({
        id: name,
        tabId,
        url: `${site}/${name}`,
        host: "127.0.0.1",
        label: name,
        kind: "hls",
        contentType: "application/vnd.apple.mpegurl",
        referrer: `${site}/video`,
        seenAt: Date.now(),
      });
      await globalThis.chrome.storage.session.set({
        downdeck_streams_v1: { entries: [entry("third.m3u8"), entry("drm.m3u8"), entry("master.m3u8")] },
      });
    },
    { tabId: videoTab, site: origin },
  );
  await empty.bringToFront();
  await badgeIs("", "tab without streams");
  await video.bringToFront();
  await badgeIs("3", "tab with three streams");
  await empty.bringToFront();
  await badgeIs("", "back on the empty tab");
  await video.bringToFront();
  await badgeIs("3", "back on the video tab");
  hits.length = 0;

  // 2. Shortcut.
  const command = await sw.evaluate(async () =>
    (await globalThis.chrome.commands.getAll()).find((c) => c.name === "open-stream-picker"),
  );
  assert.equal(command?.shortcut, "Alt+Shift+V", JSON.stringify(command));
  // Without `openPopup` (Chromium before 127) the picker opens in a window of its own.
  await sw.evaluate(() => {
    globalThis.chrome.action.openPopup = () => Promise.reject(new Error("not available"));
  });
  const opened = context.waitForEvent("page", { timeout: 8_000 });
  await sw.evaluate((id) => {
    globalThis.chrome.commands.onCommand.dispatch("open-stream-picker", { id });
  }, videoTab);
  const picker = await opened;
  await picker.waitForURL(`chrome-extension://${extId}/popup.html#picker=${videoTab}`);

  // 3. Picker.
  const panel = picker.getByRole("region", { name: "Save video" });
  await panel.getByLabel("Quality").waitFor({ timeout: 5_000 });
  assert.deepEqual(await panel.getByLabel("Quality").locator("option").allInnerTexts(), [
    "Best quality",
    "1080p · 5.0 Mbit/s",
    "720p · 2.5 Mbit/s",
  ]);
  assert.equal(await panel.getByLabel("Audio").inputValue(), "1", "the default track is chosen");
  assert.equal(await panel.locator("b").count(), 0, "a track name is never markup");
  await panel.getByLabel("Quality").selectOption("1");
  await panel.getByRole("button", { name: "Download as MP4" }).click();
  await panel.getByRole("button", { name: "Sent to Downdeck" }).waitFor({ timeout: 5_000 });
  await badgeIs("✓", "the result covers the count");

  const frames = await sw.evaluate(() => globalThis.frames);
  const streamFrames = frames.filter((f) => f.op.endsWith("_stream")).map(({ rid, ...f }) => {
    assert.equal(typeof rid, "number");
    return f;
  });
  const consent = { cookies: false, authorization: false };
  assert.deepEqual(streamFrames, [
    {
      v: 1,
      op: "inspect_stream",
      url: `${origin}/master.m3u8`,
      referrer: `${origin}/video`,
      headers: null,
      consent,
    },
    {
      v: 1,
      op: "enqueue_stream",
      url: `${origin}/master.m3u8`,
      referrer: `${origin}/video`,
      consent,
      variant_id: 1,
      audio_id: 1,
      ...(streamFrames[1]?.source_title ? { source_title: "Site" } : {}),
    },
  ]);

  // 4. DRM.
  await panel.getByLabel("Video").selectOption(`${origin}/drm.m3u8`);
  await panel.getByText("DRM — Unsupported").waitFor({ timeout: 5_000 });
  assert.equal(await panel.getByRole("button", { name: /Download|Sent/ }).count(), 0);
  const refused = await picker.evaluate(
    ({ tabId, url }) => globalThis.chrome.runtime.sendMessage({ type: "send_stream", tabId, url }),
    { tabId: videoTab, url: `${origin}/drm.m3u8` },
  );
  assert.deepEqual(refused, { ok: false, error: "refused" });

  await picker.close();
  await video.bringToFront();
  await badgeIs("3", "the count returns after the result");
  assert.deepEqual(hits, [], "the extension must request nothing from the site");

  console.log(
    JSON.stringify({
      ok: true,
      browser: context.browser()?.version() ?? "chromium",
      badge: ["", "3", "✓", "3"],
      shortcut: command.shortcut,
      frames: streamFrames.map((f) => f.op),
      siteRequests: hits.length,
    }),
  );
} finally {
  if (context) await context.close().catch(() => {});
  site.close();
  rmSync(profileDir, { recursive: true, force: true });
}
