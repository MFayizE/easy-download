// Live Native Messaging E2E test for Milestone 3.4 (Windows Edge/Brave, Linux/macOS Chromium).
// Uses a temporary portable root, registers via `downdeck native-host install --yes` for the target
// browser ONLY, exercises real `chrome.runtime.connectNative("io.github.mfayize.downdeck.native_host")`,
// and ALWAYS uninstalls inside `finally` leaving zero HKCU/manifest residue.
//
// Prerequisites:
//   - `cargo build -p dm-daemon -p dm-cli -p dm-native-host` (debug binaries in repo target/debug)
//     (or release/dist with `--features dev-extension-ids` via DOWNDECK_BIN_DIR)
//   - `npm run build:chrome:dev` in apps/extension
//
// Run from apps/extension:
//   node e2e/m34-e2e.mjs edge
//   node e2e/m34-e2e.mjs brave
//   node e2e/m34-e2e.mjs chromium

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
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "@playwright/test";
import { closeWelcomePage } from "./welcome.mjs";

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
  return undefined; // Playwright bundled Chromium.
}

const BROWSER_EXE = resolveBrowserExe();
const EXT_DIR = resolve(".output/chrome-mv3-dev");
const REPO_ROOT = resolve("../..");
const BIN_DIR = process.env.DOWNDECK_BIN_DIR ? resolve(process.env.DOWNDECK_BIN_DIR) : join(REPO_ROOT, "target", "debug");
const EXT = IS_WIN ? ".exe" : "";
for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
  assert.ok(existsSync(join(BIN_DIR, `${bin}${EXT}`)), `Missing ${bin}${EXT} in ${BIN_DIR}`);
}
assert.ok(existsSync(join(EXT_DIR, "manifest.json")), "Run `npm run build:chrome:dev` first");

const tmp = mkdtempSync(join(tmpdir(), `downdeck-m34-${BROWSER_ARG}-`));
const portableDir = join(tmp, "portable");
const profileDir = join(tmp, "profile");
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
  "--json",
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
const statusArgs = [
  "--portable",
  portableDir,
  "native-host",
  "status",
  "--browser",
  BROWSER_ARG,
  ...(manifestDirOverride ? ["--manifest-dir", manifestDirOverride] : []),
  "--json",
];

let ctx;
let daemonProc;
const hadStateBefore = installExists();
let installedByUs = false;
let exitCode = 0;

try {
  // 1. Launch browser with dev extension loaded. Nothing is registered yet: with a connector, the
  // extension would start the daemon by itself.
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

  // 2. Register explicitly in portable mode (zero implicit writes).
  const installOut = execFileSync(downdeckBin, installArgs, { encoding: "utf8" });
  installedByUs = true;
  const plan = JSON.parse(installOut);
  assert.equal(plan.mode.mode, "portable");
  assert.ok(installExists(), `Expected native host registration after install`);

  const statusJson = execFileSync(downdeckBin, statusArgs, { encoding: "utf8" });
  const rows = JSON.parse(statusJson);
  assert.equal(rows[0].status.state, "installed");
  assert.equal(rows[0].status.mode, "portable");

  // 3. Round-trip hello while daemon is offline.
  const offlineHello = await sw.evaluate(async () => {
    const t0 = performance.now();
    const reply = await new Promise((res, rej) => {
      const port = globalThis.chrome.runtime.connectNative("io.github.mfayize.downdeck.native_host");
      const timer = setTimeout(() => rej(new Error("native hello timeout")), 5000);
      port.onMessage.addListener((msg) => {
        clearTimeout(timer);
        port.disconnect();
        res(msg);
      });
      port.onDisconnect.addListener(() => {
        clearTimeout(timer);
        rej(new Error(globalThis.chrome.runtime.lastError?.message ?? "disconnected"));
      });
      port.postMessage({ v: 1, rid: 1, op: "hello", client: { kind: "chrome", ext_version: "0.1.0" } });
    });
    return { reply, ms: Number((performance.now() - t0).toFixed(2)) };
  });
  assert.equal(offlineHello.reply.ok, true, `offline hello failed: ${JSON.stringify(offlineHello.reply)}`);
  assert.equal(offlineHello.reply.daemon.state, "offline");

  // 4. Start portable daemon, verify online hello + status + SSRF fail-open enqueue.
  daemonProc = spawn(daemonBin, ["--portable", portableDir], {
    stdio: "ignore",
    detached: false,
  });
  const online = await sw.evaluate(async () => {
    const call = (rid, op, extra = {}) =>
      new Promise((res, rej) => {
        const port = globalThis.chrome.runtime.connectNative("io.github.mfayize.downdeck.native_host");
        const timer = setTimeout(() => rej(new Error(`${op} timeout`)), 5000);
        port.onMessage.addListener((msg) => {
          clearTimeout(timer);
          port.disconnect();
          res(msg);
        });
        port.onDisconnect.addListener(() => {
          clearTimeout(timer);
          rej(new Error(globalThis.chrome.runtime.lastError?.message ?? "disconnected"));
        });
        port.postMessage({ v: 1, rid, op, ...extra });
      });

    let hello = null;
    let helloMs = 0;
    for (let i = 0; i < 25; i++) {
      const t0 = performance.now();
      hello = await call(10 + i, "hello", { client: { kind: "chrome", ext_version: "0.1.0" } });
      helloMs = Number((performance.now() - t0).toFixed(2));
      if (hello?.daemon?.state === "online") break;
      await new Promise((r) => setTimeout(r, 200));
    }
    const status = await call(100, "status");
    const ssrf = await call(101, "enqueue", {
      source: "intercept",
      items: [
        {
          url: "http://127.0.0.1:9/secret.bin",
          filename_hint: "secret.bin",
          consent: { cookies: false, authorization: false },
        },
      ],
    });
    return { hello, helloMs, status, ssrf };
  });

  assert.equal(online.hello.daemon?.state, "online", `daemon did not come online: ${JSON.stringify(online.hello)}`);
  assert.equal(online.hello.daemon?.portable, true);
  assert.equal(online.status.ok, true, `status failed: ${JSON.stringify(online.status)}`);
  const ssrfErr = online.ssrf.rejected?.[0]?.code ?? online.ssrf.error?.code;
  assert.ok(ssrfErr, `expected SSRF rejection, got: ${JSON.stringify(online.ssrf)}`);

  // 5. Verify daemon-kill returns offline cleanly.
  daemonProc.kill("SIGKILL");
  daemonProc = undefined;
  await new Promise((r) => setTimeout(r, 350));
  const afterKill = await sw.evaluate(async () =>
    new Promise((res, rej) => {
      const port = globalThis.chrome.runtime.connectNative("io.github.mfayize.downdeck.native_host");
      const timer = setTimeout(() => rej(new Error("timeout")), 5000);
      port.onMessage.addListener((msg) => {
        clearTimeout(timer);
        port.disconnect();
        res(msg);
      });
      port.postMessage({ v: 1, rid: 200, op: "hello", client: { kind: "chrome", ext_version: "0.1.0" } });
    }),
  );
  assert.equal(afterKill.daemon.state, "offline");

  console.log(
    JSON.stringify({
      browser: BROWSER_ARG,
      executable: BROWSER_EXE ?? "playwright-chromium",
      extId,
      offlineHelloMs: offlineHello.ms,
      onlineHelloMs: online.helloMs,
      portable: online.hello.daemon.portable,
      ssrfRejectedAs: ssrfErr,
      afterKillState: afterKill.daemon.state,
      result: "PASS",
    }),
  );
} catch (err) {
  console.error(err);
  exitCode = 1;
} finally {
  if (ctx) {
    await Promise.race([
      ctx.close().catch(() => {}),
      new Promise((r) => setTimeout(r, 4_000)),
    ]);
  }
  if (daemonProc) {
    try {
      daemonProc.kill("SIGKILL");
    } catch {
      // already exited
    }
  }
  if (installedByUs) {
    execFileSync(downdeckBin, uninstallArgs, { stdio: "ignore" });
    assert.equal(installExists(), hadStateBefore, "uninstall must restore prior native host state");
  }
  rmSync(tmp, { recursive: true, force: true });
  process.exit(exitCode);
}
