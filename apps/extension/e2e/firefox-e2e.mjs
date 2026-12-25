// Live Firefox MV3 Native Messaging E2E test closing Spikes S8 and S1 in Linux CI.
// Requires a non-Snap Firefox build (e.g. Mozilla APT .deb from packages.mozilla.org).
// Uses Firefox's built-in Remote Debugging Protocol (RDP) over loopback TCP — zero extra npm deps.
//
// Proves:
//   - S8: Real Firefox MV3 extension loads with gecko ID `downdeck@mfayize.github.io`, calls
//         `browser.runtime.connectNative("io.github.mfayize.downdeck.native_host")` -> `hello` (offline) ->
//         `start_daemon` -> `hello` (online, portable) -> `status` -> SSRF `127.0.0.1` rejected ->
//         daemon killed -> `hello` (offline).
//   - S1: Positive control confirms `downdeck-native-host` is alive while the port is open; after
//         closing the port AND after the extension's `20 s` idle disconnect, `0` `downdeck-native-host`
//         processes remain alive (Firefox does not pin an orphaned native host).
//
// Run from apps/extension:
//   node e2e/firefox-e2e.mjs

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
import net from "node:net";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";

const GECKO_ID = "downdeck@mfayize.github.io";
const EXT_DIR = resolve(".output/firefox-mv3");
const REPO_ROOT = resolve("../..");
const BIN_DIR = process.env.DOWNDECK_BIN_DIR ? resolve(process.env.DOWNDECK_BIN_DIR) : join(REPO_ROOT, "target", "debug");
const FIREFOX_EXE = process.env.DOWNDECK_FIREFOX_EXE || "firefox";

for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
  assert.ok(existsSync(join(BIN_DIR, bin)), `Missing ${bin} in ${BIN_DIR}`);
}
assert.ok(existsSync(join(EXT_DIR, "manifest.json")), "Run `npm run build:firefox` first");

const ffVersion = execFileSync(FIREFOX_EXE, ["--version"], { encoding: "utf8" }).trim();
console.error(`[firefox-e2e] using ${FIREFOX_EXE}: ${ffVersion}`);

function freePort() {
  return new Promise((res, rej) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => res(port));
    });
    s.on("error", rej);
  });
}

class RdpClient {
  constructor(socket) {
    this.socket = socket;
    this.buf = Buffer.alloc(0);
    this.queue = [];
    this.waiters = [];
    this.error = null;
    socket.on("data", (chunk) => {
      this.buf = Buffer.concat([this.buf, chunk]);
      this.drain();
    });
    socket.on("error", (err) => {
      this.error = err;
      while (this.waiters.length) this.waiters.shift().rej(err);
    });
    socket.on("close", () => {
      const err = this.error ?? new Error("RDP socket closed");
      while (this.waiters.length) this.waiters.shift().rej(err);
    });
  }

  drain() {
    while (true) {
      const colon = this.buf.indexOf(0x3a); // ':'
      if (colon === -1) return;
      const len = Number.parseInt(this.buf.subarray(0, colon).toString("ascii"), 10);
      if (!Number.isFinite(len) || len < 0) return;
      if (this.buf.length < colon + 1 + len) return;
      const body = this.buf.subarray(colon + 1, colon + 1 + len).toString("utf8");
      this.buf = this.buf.subarray(colon + 1 + len);
      const msg = JSON.parse(body);
      if (this.waiters.length) {
        this.waiters.shift().res(msg);
      } else {
        this.queue.push(msg);
      }
    }
  }

  nextMessage(timeoutMs = 15_000) {
    if (this.queue.length) return Promise.resolve(this.queue.shift());
    return new Promise((res, rej) => {
      const timer = setTimeout(() => {
        const idx = this.waiters.findIndex((w) => w.res === wrappedRes);
        if (idx >= 0) this.waiters.splice(idx, 1);
        rej(new Error(`RDP receive timeout after ${timeoutMs} ms`));
      }, timeoutMs);
      const wrappedRes = (m) => {
        clearTimeout(timer);
        res(m);
      };
      const wrappedRej = (e) => {
        clearTimeout(timer);
        rej(e);
      };
      this.waiters.push({ res: wrappedRes, rej: wrappedRej });
    });
  }

  sendRaw(obj) {
    const json = JSON.stringify(obj);
    const bytes = Buffer.from(json, "utf8");
    this.socket.write(`${bytes.length}:${json}`);
  }

  async request(obj, predicate, timeoutMs = 15_000) {
    this.sendRaw(obj);
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const msg = await this.nextMessage(Math.max(500, deadline - Date.now()));
      if (!predicate || predicate(msg)) return msg;
    }
    throw new Error(`RDP request timed out waiting for reply to ${obj.type}`);
  }

  close() {
    this.socket.destroy();
  }
}

async function connectRdp(port, timeoutMs = 15_000) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    try {
      const socket = await new Promise((res, rej) => {
        const s = net.connect(port, "127.0.0.1");
        s.once("connect", () => res(s));
        s.once("error", rej);
      });
      const client = new RdpClient(socket);
      const greeting = await client.nextMessage(5_000);
      assert.equal(greeting.from, "root", `unexpected RDP greeting: ${JSON.stringify(greeting)}`);
      return client;
    } catch {
      await new Promise((r) => setTimeout(r, 200));
    }
  }
  throw new Error(`Could not connect to Firefox RDP on 127.0.0.1:${port}`);
}

let evalSeq = 0;

async function evalInActor(rdp, consoleActor, expr, timeoutMs = 30_000) {
  const started = await rdp.request(
    { to: consoleActor, type: "evaluateJSAsync", text: expr },
    (m) => m.from === consoleActor && (m.type === "evaluationResult" || m.resultID),
    timeoutMs,
  );
  let ev = started;
  if (ev.type !== "evaluationResult") {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const msg = await rdp.nextMessage(Math.max(500, deadline - Date.now()));
      if (msg.from === consoleActor && msg.type === "evaluationResult" && msg.resultID === started.resultID) {
        ev = msg;
        break;
      }
    }
  }
  if (ev.exception) {
    throw new Error(`Extension JS exception: ${ev.exceptionMessage ?? JSON.stringify(ev.exception)}`);
  }
  if (typeof ev.result === "string") return ev.result;
  if (ev.result && typeof ev.result === "object" && ev.result.type === "longString") {
    const full = await rdp.request(
      { to: ev.result.actor, type: "substring", start: 0, end: ev.result.length },
      (m) => m.from === ev.result.actor && typeof m.substring === "string",
    );
    return full.substring;
  }
  return ev.result;
}

async function evalAsyncInActor(rdp, consoleActor, asyncFnExpr, timeoutMs = 30_000) {
  const slot = `__downdeckEval_${++evalSeq}`;
  await evalInActor(
    rdp,
    consoleActor,
    `(() => {
      globalThis.${slot} = { done: false };
      (${asyncFnExpr})()
        .then((v) => { globalThis.${slot} = { done: true, ok: true, value: typeof v === "string" ? v : JSON.stringify(v) }; })
        .catch((e) => { globalThis.${slot} = { done: true, ok: false, error: (e?.name || "Error") + ": " + (e?.message ?? String(e)) + (e?.stack ? "\\n" + e.stack : "") }; });
      return "started";
    })()`,
    10_000,
  );
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const raw = await evalInActor(
      rdp,
      consoleActor,
      `(() => { const s = globalThis.${slot}; if (!s?.done) return ""; delete globalThis.${slot}; return JSON.stringify(s); })()`,
      10_000,
    );
    if (typeof raw === "string" && raw.length > 0) {
      const parsed = JSON.parse(raw);
      if (!parsed.ok) throw new Error(`Extension async error: ${parsed.error}`);
      return parsed.value;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`evalAsyncInActor timed out after ${timeoutMs} ms`);
}

function listPidsMatching(needle) {
  try {
    const out = execFileSync("pgrep", ["-f", needle], { encoding: "utf8" }).trim();
    if (!out) return [];
    return out
      .split(/\s+/)
      .map((s) => Number.parseInt(s, 10))
      .filter((n) => Number.isFinite(n) && n !== process.pid);
  } catch {
    return [];
  }
}

const tmp = mkdtempSync(join(tmpdir(), "downdeck-ff-e2e-"));
const portableDir = join(tmp, "portable");
const profileDir = join(tmp, "profile");
mkdirSync(portableDir, { recursive: true });
mkdirSync(profileDir, { recursive: true });
writeFileSync(join(portableDir, ".portable"), "");
for (const bin of ["downdeck", "downdeck-daemon", "downdeck-native-host"]) {
  copyFileSync(join(BIN_DIR, bin), join(portableDir, bin));
}
const downdeckBin = join(portableDir, "downdeck");
const hostBin = join(portableDir, "downdeck-native-host");
const daemonBin = join(portableDir, "downdeck-daemon");
const manifestPath = join(homedir(), ".mozilla/native-messaging-hosts/io.github.mfayize.downdeck.native_host.json");

writeFileSync(
  join(profileDir, "user.js"),
  [
    'user_pref("devtools.debugger.remote-enabled", true);',
    'user_pref("devtools.debugger.prompt-connection", false);',
    'user_pref("devtools.chrome.enabled", true);',
    'user_pref("xpinstall.signatures.required", false);',
    'user_pref("browser.shell.checkDefaultBrowser", false);',
    'user_pref("datareporting.policy.dataSubmissionEnabled", false);',
    'user_pref("toolkit.telemetry.enabled", false);',
    'user_pref("extensions.autoDisableScopes", 0);',
    // The first-run terms dialog blocks every tab switch while it is open.
    'user_pref("termsofuse.bypassNotification", true);',
  ].join("\n") + "\n",
);

let installed = false;
let ffProc;
let rdp;
let exitCode = 0;

try {
  // 1. Launch real non-Snap Firefox with Remote Debugging Protocol enabled. Nothing is registered
  // yet: with a connector, the extension would start the daemon by itself.
  const rdpPort = await freePort();
  ffProc = spawn(
    FIREFOX_EXE,
    ["--headless", "--no-remote", "--profile", profileDir, "--start-debugger-server", String(rdpPort), "about:blank"],
    { stdio: "ignore" },
  );
  rdp = await connectRdp(rdpPort, 20_000);

  const root = await rdp.request({ to: "root", type: "getRoot" }, (m) => m.from === "root" && m.addonsActor);
  const installedAddon = await rdp.request(
    { to: root.addonsActor, type: "installTemporaryAddon", addonPath: EXT_DIR, openDevTools: false },
    (m) => m.from === root.addonsActor && (m.addon || m.error),
    20_000,
  );
  assert.ok(!installedAddon.error, `installTemporaryAddon failed: ${JSON.stringify(installedAddon)}`);
  assert.equal(installedAddon.addon?.id, GECKO_ID, `expected ${GECKO_ID}, got ${JSON.stringify(installedAddon)}`);

  // Find the webExtensionDescriptor actor and obtain its consoleActor.
  const listAddons = await rdp.request(
    { to: "root", type: "listAddons" },
    (m) => m.from === "root" && Array.isArray(m.addons),
  );
  const desc = listAddons.addons.find((a) => a.id === GECKO_ID);
  assert.ok(desc?.actor, `Missing addon descriptor for ${GECKO_ID}: ${JSON.stringify(listAddons.addons.map((a) => a.id))}`);

  const watcherMsg = await rdp.request(
    { to: desc.actor, type: "getWatcher", isServerTargetSwitchingEnabled: true },
    (m) => m.from === desc.actor && (m.actor || m.watcher || m.error),
  );
  assert.ok(!watcherMsg.error, `getWatcher failed: ${JSON.stringify(watcherMsg)}`);
  const watcherActor = watcherMsg.actor ?? watcherMsg.watcher?.actor;
  assert.ok(watcherActor, `Missing watcherActor in getWatcher reply: ${JSON.stringify(watcherMsg)}`);

  rdp.sendRaw({ to: watcherActor, type: "watchTargets", targetType: "frame" });
  let consoleActor = null;
  let targetUrl = "";
  const seenTargets = [];
  const targetDeadline = Date.now() + 15_000;
  while (Date.now() < targetDeadline) {
    const msg = await rdp.nextMessage(Math.max(500, targetDeadline - Date.now()));
    if (msg.from === watcherActor && msg.type === "target-available-form") {
      seenTargets.push({ url: msg.target?.url, hasConsole: Boolean(msg.target?.consoleActor) });
      const url = msg.target?.url ?? "";
      // The welcome page, which opens after the installation, is a target too.
      if (msg.target?.consoleActor && (!url || (url.startsWith("moz-extension://") && !url.endsWith("/welcome.html")))) {
        consoleActor = msg.target.consoleActor;
        targetUrl = msg.target.url ?? "";
        break;
      }
    }
    if (msg.from === watcherActor && msg.error) {
      throw new Error(`watchTargets failed: ${JSON.stringify(msg)}`);
    }
  }
  console.error(`[firefox-e2e] attached target=${targetUrl || "(empty)"} seen=${JSON.stringify(seenTargets)}`);
  assert.ok(consoleActor, `Did not receive target-available-form consoleActor for ${GECKO_ID}; seen=${JSON.stringify(seenTargets)}`);

  // 2. Register Firefox native host manifest (`allowed_extensions: ["downdeck@mfayize.github.io"]`).
  const installOut = execFileSync(
    downdeckBin,
    ["--portable", portableDir, "native-host", "install", "--browser", "firefox", "--yes", "--json"],
    { encoding: "utf8" },
  );
  installed = true;
  const plan = JSON.parse(installOut);
  assert.equal(plan.mode.mode, "portable");
  assert.ok(existsSync(manifestPath), `Missing Firefox manifest at ${manifestPath}`);

  const statusRows = JSON.parse(
    execFileSync(
      downdeckBin,
      ["--portable", portableDir, "native-host", "status", "--browser", "firefox", "--json"],
      { encoding: "utf8" },
    ),
  );
  assert.equal(statusRows[0].status.state, "installed");
  assert.equal(statusRows[0].status.mode, "portable");

  // 3. S8: Run hello (offline) -> start_daemon -> hello (online, portable) -> status -> SSRF rejected.
  const s8Raw = await evalAsyncInActor(
    rdp,
    consoleActor,
    `async () => {
      const api = globalThis.browser ?? globalThis.chrome;
      const call = (rid, op, extra = {}) =>
        new Promise((res, rej) => {
          const p = api.runtime.connectNative("io.github.mfayize.downdeck.native_host");
          const t = setTimeout(() => { try { p.disconnect(); } catch {} rej(new Error(op + " timeout")); }, 7000);
          p.onMessage.addListener((m) => { clearTimeout(t); p.disconnect(); res(m); });
          p.onDisconnect.addListener(() => { clearTimeout(t); rej(new Error(p.error?.message ?? api.runtime.lastError?.message ?? "disconnected")); });
          p.postMessage({ v: 1, rid, op, ...extra });
        });
      const tOff = performance.now();
      const offline = await call(1, "hello", { client: { kind: "firefox", ext_version: "0.1.0" } });
      const offlineHelloMs = Number((performance.now() - tOff).toFixed(2));
      const started = await call(2, "start_daemon");
      let online = null;
      let onlineHelloMs = 0;
      for (let i = 0; i < 30; i++) {
        const tOn = performance.now();
        online = await call(10 + i, "hello", { client: { kind: "firefox", ext_version: "0.1.0" } });
        onlineHelloMs = Number((performance.now() - tOn).toFixed(2));
        if (online?.daemon?.state === "online") break;
        await new Promise((r) => setTimeout(r, 200));
      }
      const status = await call(100, "status");
      const ssrf = await call(101, "enqueue", {
        source: "intercept",
        items: [{ url: "http://127.0.0.1:9/secret.bin", filename_hint: "secret.bin", consent: { cookies: false, authorization: false } }],
      });
      return JSON.stringify({ offline, offlineHelloMs, startedOk: started.ok, online, onlineHelloMs, status, ssrf });
    }`,
    30_000,
  );
  const s8 = JSON.parse(s8Raw);
  assert.equal(s8.offline.ok, true, `offline hello failed: ${JSON.stringify(s8.offline)}`);
  assert.equal(s8.offline.daemon?.state, "offline");
  assert.equal(s8.online.daemon?.state, "online", `daemon did not start online: ${JSON.stringify(s8.online)}`);
  assert.equal(s8.online.daemon?.portable, true);
  assert.equal(s8.status.ok, true);
  const ssrfErr = s8.ssrf.rejected?.[0]?.code ?? s8.ssrf.error?.code;
  assert.ok(ssrfErr, `expected SSRF rejection, got: ${JSON.stringify(s8.ssrf)}`);

  // 3b. Phase 7 M7.2: stream calls, shortcut, badge and picker with the real host and daemon.
  const m72Raw = await evalAsyncInActor(
    rdp,
    consoleActor,
    `async () => {
      const api = globalThis.browser;
      const pause = (ms) => new Promise((r) => setTimeout(r, ms));
      const until = async (what, read) => {
        for (let i = 0; i < 100; i++) {
          const value = await read();
          if (value) return value;
          await pause(100);
        }
        throw new Error("timed out: " + what);
      };
      const welcome = await until("the welcome page", () =>
        api.extension.getViews({ type: "tab" }).find((w) => w.location.pathname === "/welcome.html"));
      await api.tabs.remove((await welcome.browser.tabs.getCurrent()).id);
      const call = (rid, op) =>
        new Promise((res, rej) => {
          const p = api.runtime.connectNative("io.github.mfayize.downdeck.native_host");
          const t = setTimeout(() => { try { p.disconnect(); } catch {} rej(new Error(op + " timeout")); }, 7000);
          p.onMessage.addListener((m) => { clearTimeout(t); p.disconnect(); res(m); });
          p.postMessage({ v: 1, rid, op, url: "http://127.0.0.1:9/a.m3u8", consent: { cookies: false, authorization: false } });
        });
      const refused = [await call(110, "inspect_stream"), await call(111, "enqueue_stream")]
        .map((m) => m.error?.daemon_code ?? JSON.stringify(m));
      const command = (await api.commands.getAll()).find((c) => c.name === "open-stream-picker");

      const other = await api.tabs.create({ url: "about:blank", active: true });
      const video = await api.tabs.create({ url: "about:blank", active: true });
      const entry = (name) => ({
        id: name, tabId: video.id, url: "http://127.0.0.1:9/" + name, host: "127.0.0.1",
        label: name, kind: "hls", contentType: "", seenAt: Date.now(),
      });
      const page = await api.tabs.create({ url: api.runtime.getURL("popup.html") + "#picker=" + video.id, active: false });
      const picker = () => api.extension.getViews({ type: "tab" }).find((w) => w.location.hash === "#picker=" + video.id);
      const panelIn = (w) => w?.document.querySelector('section[aria-label="Save video"]');
      await until("picker page", () => panelIn(picker()));
      // A new address drops the streams of that tab, and the background page stores its own list
      // within 200 ms. The entries are written after that, and a read makes it take them over.
      await pause(600);
      await api.storage.session.set({ downdeck_streams_v1: { entries: [entry("a.m3u8"), entry("b.m3u8")] } });
      const taken = await picker().browser.runtime.sendMessage({ type: "get_tab_streams", tabId: video.id });
      if (taken?.length !== 2) throw new Error("streams not taken over: " + JSON.stringify(taken));
      await api.tabs.reload(page.id);
      const panel = await until("picker with streams", () => {
        const p = panelIn(picker());
        return p?.querySelector("option") ? p : null;
      });
      const choices = [...panel.querySelectorAll("option")].map((o) => o.textContent);
      const failure = await until("answer", () => panel.querySelector('[role="alert"]')?.textContent);
      const buttons = [...panel.querySelectorAll("button")].map((b) => b.ariaLabel ?? b.textContent.trim());
      await api.tabs.remove(page.id);

      const badge = async (tab, text) => {
        await api.tabs.update(tab.id, { active: true });
        await until("badge " + text, async () => (await api.action.getBadgeText({})) === text);
        return text;
      };
      const badges = [await badge(other, ""), await badge(video, "2"), await badge(other, "")];
      await api.storage.session.remove("downdeck_streams_v1");
      await api.tabs.remove([other.id, video.id]);
      return JSON.stringify({ refused, shortcut: command?.shortcut, choices, failure, buttons, badges });
    }`,
    60_000,
  );
  const m72 = JSON.parse(m72Raw);
  assert.deepEqual(m72.refused, ["SsrfBlocked", "SsrfBlocked"]);
  assert.equal(m72.shortcut, "Alt+Shift+V");
  assert.deepEqual(m72.choices, ["b.m3u8 · HLS · 127.0.0.1", "a.m3u8 · HLS · 127.0.0.1"]);
  assert.equal(m72.failure, "Downdeck could not read this video.");
  assert.deepEqual(m72.buttons, ["Close"], "no download without an inspection");
  assert.deepEqual(m72.badges, ["", "2", ""]);

  // Kill the daemon process started by `start_daemon` and verify `offline`.
  const daemonPids = listPidsMatching(daemonBin);
  assert.ok(daemonPids.length >= 1, "expected running downdeck-daemon PID started by start_daemon");
  for (const pid of daemonPids) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // already exited
    }
  }
  await new Promise((r) => setTimeout(r, 400));

  const afterKillRaw = await evalAsyncInActor(
    rdp,
    consoleActor,
    `async () => {
      const api = globalThis.browser ?? globalThis.chrome;
      const reply = await new Promise((res, rej) => {
        const p = api.runtime.connectNative("io.github.mfayize.downdeck.native_host");
        const t = setTimeout(() => { try { p.disconnect(); } catch {} rej(new Error("timeout")); }, 5000);
        p.onMessage.addListener((m) => { clearTimeout(t); p.disconnect(); res(m); });
        p.onDisconnect.addListener(() => { clearTimeout(t); rej(new Error(p.error?.message ?? api.runtime.lastError?.message ?? "disconnected")); });
        p.postMessage({ v: 1, rid: 200, op: "hello", client: { kind: "firefox", ext_version: "0.1.0" } });
      });
      return JSON.stringify(reply);
    }`,
  );
  const afterKill = JSON.parse(afterKillRaw);
  assert.equal(afterKill.daemon?.state, "offline", `expected offline after kill, got: ${JSON.stringify(afterKill)}`);

  // 4. S1: Positive control (host alive while port open), then explicit disconnect -> 0 host PIDs.
  // The picker in step 3b used the extension's own connection, which closes after 20 s without use.
  for (let i = 0; i < 250 && listPidsMatching(hostBin).length > 0; i++) {
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.deepEqual(listPidsMatching(hostBin), [], "S1 FAIL: downdeck-native-host still alive after the picker was closed");
  await evalInActor(
    rdp,
    consoleActor,
    `(() => {
      const api = globalThis.browser ?? globalThis.chrome;
      globalThis.__downdeckS1Port = api.runtime.connectNative("io.github.mfayize.downdeck.native_host");
      globalThis.__downdeckS1Port.postMessage({ v: 1, rid: 300, op: "hello", client: { kind: "firefox", ext_version: "0.1.0" } });
      return "opened";
    })()`,
  );
  await new Promise((r) => setTimeout(r, 400));
  const openHostPids = listPidsMatching(hostBin);
  assert.ok(openHostPids.length >= 1, "S1 positive control: expected downdeck-native-host running while port is open");

  const tDisc = Date.now();
  await evalInActor(
    rdp,
    consoleActor,
    `(() => { globalThis.__downdeckS1Port?.disconnect(); delete globalThis.__downdeckS1Port; return "closed"; })()`,
  );
  let disconnectExitMs = -1;
  for (let i = 0; i < 40; i++) {
    if (listPidsMatching(hostBin).length === 0) {
      disconnectExitMs = Date.now() - tDisc;
      break;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.ok(disconnectExitMs >= 0, `S1 FAIL: downdeck-native-host still alive after disconnect: ${listPidsMatching(hostBin)}`);

  // Also prove real background.ts 20 s idle disconnect drops the host to 0 PIDs.
  await evalAsyncInActor(
    rdp,
    consoleActor,
    `async () => {
      const api = globalThis.browser ?? globalThis.chrome;
      const p = api.runtime.connect({ name: "popup" });
      await new Promise((r) => setTimeout(r, 600));
      p.disconnect();
      return "popup_closed";
    }`,
  );
  await new Promise((r) => setTimeout(r, 22_000));
  const postIdlePids = listPidsMatching(hostBin);
  assert.deepEqual(postIdlePids, [], `S1 FAIL: downdeck-native-host pinned after 20 s idle disconnect: ${postIdlePids}`);

  console.log(
    JSON.stringify({
      browser: "firefox",
      version: ffVersion,
      geckoId: GECKO_ID,
      s8: {
        offlineHelloMs: s8.offlineHelloMs,
        onlineHelloMs: s8.onlineHelloMs,
        portable: s8.online.daemon.portable,
        startDaemonOk: s8.startedOk,
        ssrfRejectedAs: ssrfErr,
        afterKillState: afterKill.daemon.state,
        result: "PASS",
      },
      s1: {
        positiveControlHostPids: openHostPids.length,
        disconnectExitMs,
        postIdleHostPids: postIdlePids.length,
        result: "PASS",
      },
      m72: { ...m72, result: "PASS" },
      result: "PASS",
    }),
  );
} catch (err) {
  console.error(err);
  exitCode = 1;
} finally {
  if (rdp) rdp.close();
  if (ffProc) {
    try {
      ffProc.kill("SIGKILL");
    } catch {
      // already exited
    }
  }
  for (const pid of [...listPidsMatching(daemonBin), ...listPidsMatching(hostBin)]) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // already exited
    }
  }
  if (installed) {
    execFileSync(
      downdeckBin,
      ["--portable", portableDir, "native-host", "uninstall", "--browser", "firefox", "--yes"],
      { stdio: "ignore" },
    );
    assert.equal(existsSync(manifestPath), false, "uninstall must remove Firefox manifest");
  }
  rmSync(tmp, { recursive: true, force: true });
  process.exit(exitCode);
}
