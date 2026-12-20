// Live Native Messaging E2E test for Milestone 3.4 (Edge 159 / Brave 159).
// Uses a temporary portable root, registers via `ezdl native-host install --yes` for the target
// browser ONLY, exercises real `chrome.runtime.connectNative("dev.easydownload.native_host")`,
// and ALWAYS uninstalls inside `finally` leaving zero HKCU residue.
//
// Prerequisites:
//   - `cargo build -p dm-daemon -p dm-cli -p dm-native-host` (debug binaries in repo target/debug)
//   - `npm run build:chrome:dev` in apps/extension
//
// Run from apps/extension:
//   node e2e/m34-e2e.mjs edge
//   node e2e/m34-e2e.mjs brave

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
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium } from "@playwright/test";

const BROWSER_ARG = (process.argv[2] ?? "edge").toLowerCase();
const BROWSER_EXE = {
  edge: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  brave: "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe",
}[BROWSER_ARG];

assert.ok(BROWSER_EXE && existsSync(BROWSER_EXE), `Browser not found for ${BROWSER_ARG}: ${BROWSER_EXE}`);

const EXT_DIR = resolve(".output/chrome-mv3-dev");
const REPO_ROOT = resolve("../..");
const TARGET_DEBUG = join(REPO_ROOT, "target", "debug");
const EXT = process.platform === "win32" ? ".exe" : "";
for (const bin of ["ezdl", "ezdl-daemon", "ezdl-native-host"]) {
  assert.ok(existsSync(join(TARGET_DEBUG, `${bin}${EXT}`)), `Missing ${bin}${EXT} in ${TARGET_DEBUG}`);
}
assert.ok(existsSync(join(EXT_DIR, "manifest.json")), "Run `npm run build:chrome:dev` first");

const tmp = mkdtempSync(join(tmpdir(), `ezdl-m34-${BROWSER_ARG}-`));
const portableDir = join(tmp, "portable");
const profileDir = join(tmp, "profile");
mkdirSync(portableDir, { recursive: true });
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

let ctx;
let daemonProc;
const hadKeyBefore = regExists();
let installedByUs = false;

try {
  // 1. Register explicitly in portable mode (zero implicit writes).
  const installOut = execFileSync(
    ezdlBin,
    ["--portable", portableDir, "native-host", "install", "--browser", BROWSER_ARG, "--yes", "--json"],
    { encoding: "utf8" },
  );
  installedByUs = true;
  const plan = JSON.parse(installOut);
  assert.equal(plan.mode.mode, "portable");
  assert.ok(regExists(), `Expected HKCU key after install: ${regKey}`);

  const statusJson = execFileSync(
    ezdlBin,
    ["--portable", portableDir, "native-host", "status", "--browser", BROWSER_ARG, "--json"],
    { encoding: "utf8" },
  );
  const rows = JSON.parse(statusJson);
  assert.equal(rows[0].status.state, "installed");
  assert.equal(rows[0].status.mode, "portable");

  // 2. Launch browser with dev extension loaded.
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

  // 3. Round-trip hello while daemon is offline.
  const offlineHello = await sw.evaluate(async () => {
    const t0 = performance.now();
    const reply = await new Promise((res, rej) => {
      const port = globalThis.chrome.runtime.connectNative("dev.easydownload.native_host");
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
        const port = globalThis.chrome.runtime.connectNative("dev.easydownload.native_host");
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

    // Wait up to 4 s for daemon health to come online.
    let hello = null;
    let helloMs = 0;
    for (let i = 0; i < 20; i++) {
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
  // Daemon rejects loopback SSRF when invoked via native host (allow_private_network cannot be smuggled).
  const ssrfErr = online.ssrf.rejected?.[0]?.code ?? online.ssrf.error?.code;
  assert.ok(ssrfErr, `expected SSRF rejection, got: ${JSON.stringify(online.ssrf)}`);

  // 5. Verify daemon-kill returns offline cleanly.
  daemonProc.kill("SIGKILL");
  daemonProc = undefined;
  await new Promise((r) => setTimeout(r, 300));
  const afterKill = await sw.evaluate(async () =>
    new Promise((res, rej) => {
      const port = globalThis.chrome.runtime.connectNative("dev.easydownload.native_host");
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
      extId,
      offlineHelloMs: offlineHello.ms,
      onlineHelloMs: online.helloMs,
      portable: online.hello.daemon.portable,
      ssrfRejectedAs: ssrfErr,
      afterKillState: afterKill.daemon.state,
      result: "PASS",
    }),
  );
} finally {
  if (ctx) await ctx.close().catch(() => {});
  if (daemonProc) {
    try {
      daemonProc.kill("SIGKILL");
    } catch {
      // already exited
    }
  }
  if (installedByUs) {
    execFileSync(
      ezdlBin,
      ["--portable", portableDir, "native-host", "uninstall", "--browser", BROWSER_ARG, "--yes"],
      { stdio: "ignore" },
    );
    assert.equal(regExists(), hadKeyBefore, "uninstall must restore prior HKCU state");
  }
  rmSync(tmp, { recursive: true, force: true });
}
