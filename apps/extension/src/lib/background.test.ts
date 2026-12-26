import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/** The parts of the browser that the background page uses, with events that a test can fire. */
const fake = vi.hoisted(() => {
  type Listener = (...args: unknown[]) => unknown;
  const event = () => {
    const listeners: Listener[] = [];
    return {
      listeners,
      addListener: (l: Listener) => void listeners.push(l),
      removeListener: (l: Listener) => void (listeners.includes(l) && listeners.splice(listeners.indexOf(l), 1)),
      fire: (...args: unknown[]) => listeners.map((l) => l(...args)),
    };
  };
  const area = () => {
    const data: Record<string, unknown> = {};
    return {
      data,
      get: async (key: string) => {
        const found = key in data ? { [key]: structuredClone(data[key]) } : {};
        await new Promise((resolve) => setTimeout(resolve, 1));
        return found;
      },
      set: async (values: object) => void Object.assign(data, structuredClone(values)),
      remove: async (key: string) => void delete data[key],
    };
  };
  const make = () => {
    const state = {
      allUrls: false,
      access: [] as object[],
      calls: [] as string[],
      downloads: [] as Array<Record<string, unknown>>,
      scripts: [] as Array<Record<string, unknown>>,
      /** The connector: gets a request and returns the rest of its answer. */
      host: (() => ({})) as (request: Record<string, unknown>) => Record<string, unknown> | null,
    };
    const note = (name: string) => async (id: unknown) => void state.calls.push(`${name}:${String(id)}`);
    const browser = {
      runtime: {
        id: "ext",
        getURL: (path: string) => `chrome-extension://ext${path}`,
        getManifest: () => ({ version: "0.1.0" }),
        onInstalled: event(),
        onStartup: event(),
        onConnect: event(),
        onMessage: event(),
        connectNative: () => {
          const port = { onMessage: event(), onDisconnect: event(), disconnect: () => {} };
          return {
            ...port,
            postMessage: (request: Record<string, unknown>) => {
              state.calls.push(String(request.op));
              const answer = state.host(request);
              queueMicrotask(() =>
                answer ? port.onMessage.fire({ v: 1, rid: request.rid, ok: true, ...answer }) : port.onDisconnect.fire(),
              );
            },
          };
        },
      },
      storage: {
        local: { ...area(), setAccessLevel: async (level: object) => void state.access.push(level) },
        session: area(),
      },
      permissions: {
        onAdded: event(),
        onRemoved: event(),
        contains: async ({ origins }: { origins?: string[] }) => Boolean(origins) && state.allUrls,
      },
      webRequest: { onBeforeRequest: event(), onBeforeRedirect: event(), onHeadersReceived: event() },
      scripting: {
        getRegisteredContentScripts: async ({ ids }: { ids: unknown[] }) => state.scripts.filter(({ id }) => ids.includes(id)),
        registerContentScripts: async (scripts: Array<Record<string, unknown>>) => void state.scripts.push(...scripts),
        unregisterContentScripts: async ({ ids }: { ids: unknown[] }) =>
          void (state.scripts = state.scripts.filter(({ id }) => !ids.includes(id))),
        executeScript: async ({ target, files }: { target: { tabId: number }; files: string[] }) =>
          void state.calls.push(`inject:${target.tabId}:${files.join()}`),
      },
      tabs: {
        onRemoved: event(),
        onActivated: event(),
        onUpdated: event(),
        query: async () => [{ id: 7 }],
        get: async () => ({ title: "A page" }),
        create: async ({ url }: { url: string }) => void state.calls.push(`tab:${url}`),
      },
      windows: { onFocusChanged: event(), create: note("window") },
      action: {
        setBadgeText: async () => {},
        setTitle: async () => {},
        setBadgeBackgroundColor: async () => {},
        openPopup: async () => void state.calls.push("popup"),
      },
      alarms: { onAlarm: event(), create: async () => {} },
      commands: { onCommand: event() },
      contextMenus: { onClicked: event(), removeAll: async () => {}, create: () => {} },
      downloads: {
        onCreated: event(),
        onDeterminingFilename: event(),
        search: async () => state.downloads,
        pause: note("pause"),
        resume: note("resume"),
        cancel: note("cancel"),
        erase: async ({ id }: { id: number }) => void state.calls.push(`erase:${id}`),
      },
    };
    return { state, browser };
  };
  return { make, now: make() };
});
vi.mock("wxt/browser", () => ({
  get browser() {
    return fake.now.browser;
  },
}));

const PAGE = { id: "ext", url: "https://example.com/watch", tab: { id: 7 } };
const OWN = { id: "ext", url: "chrome-extension://ext/popup.html" };
const FILE = "https://cdn.example.com/get/42";
const item = (over: Record<string, unknown> = {}) => ({
  id: 5,
  url: FILE,
  finalUrl: FILE,
  state: "in_progress",
  incognito: false,
  totalBytes: 9_000_000,
  mime: "application/zip",
  filename: "",
  ...over,
});
const takes =
  (matches?: string) =>
  ({ op, commit }: Record<string, unknown>): Record<string, unknown> =>
    op === "enqueue"
      ? { accepted: [{ id: "d1", state: "Running", committable: true }], rejected: [] }
      : { state: "Running", committable: true, committed: commit === true, matches };

/** A connector whose daemon does not run, and perhaps can be started. */
const offline = ({ starts = false, running = false } = {}) => (request: Record<string, unknown>) => {
  if (request.op === "hello") return { daemon: { state: running ? "online" : "offline" } };
  if (request.op === "start_daemon" && starts) running = true;
  return running ? takes("yes")(request) : { ok: false, error: { code: "daemon_offline", message: "" } };
};

/** Starts a worker. `stored` is what an earlier one has left, `wake` the event that starts this one. */
async function start({ browserName = "chrome", stored = {}, wake = () => {} } = {}) {
  vi.resetModules();
  vi.stubEnv("BROWSER", browserName);
  fake.now = fake.make();
  Object.assign(fake.now.browser.storage.session.data, stored);
  const { default: background } = await import("../../entrypoints/background");
  background.main();
  wake();
  await settle();
  return fake.now;
}
const settle = () => new Promise((resolve) => setTimeout(resolve, 20));

/** Lets the browser ask for the name of a download, and returns when the extension answered. */
async function determine(download = item()) {
  const { state, browser } = fake.now;
  state.downloads = [{ ...download, filename: "" }];
  const suggest = vi.fn(() => void state.calls.push("suggest"));
  const [waits] = browser.downloads.onDeterminingFilename.fire(download, suggest);
  expect(waits).toBe(true);
  await vi.waitFor(() => expect(suggest).toHaveBeenCalled());
  await settle();
  expect(suggest).toHaveBeenCalledTimes(1);
  return state.calls.filter((call) => call !== "hello");
}
const send = (message: unknown, sender: unknown) =>
  new Promise((resolve) => {
    const kept = fake.now.browser.runtime.onMessage.fire(message, sender, resolve);
    if (!kept.includes(true)) resolve("ignored");
  });

beforeEach(() => void vi.spyOn(console, "error").mockImplementation(() => {}));
afterEach(() => {
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

describe("a download in Chromium", () => {
  it("is held until Downdeck has it, without the access to any site", async () => {
    const { state, browser } = await start();
    const sent: Array<Record<string, unknown>> = [];
    state.host = (request) => {
      if (request.op === "enqueue") sent.push(...(request.items as Array<Record<string, unknown>>));
      return takes("yes")(request);
    };
    expect(browser.downloads.onCreated.listeners).toEqual([]);
    expect(await determine(item({ filename: "real-name.zip" }))).toEqual([
      "pause:5", "enqueue", "confirm", "confirm", "cancel:5", "erase:5", "suggest",
    ]);
    // The name that the browser found out goes with it.
    expect(sent).toMatchObject([{ url: FILE, size_hint: 9_000_000, filename_hint: "real-name.zip" }]);
  });

  it.each([
    ["another file", "no"],
    ["a connector that does not compare", undefined],
  ])("goes on in the browser after %s", async (_, matches) => {
    (await start()).state.host = takes(matches);
    expect(await determine()).toEqual(["pause:5", "enqueue", "confirm", "abort_handoff", "suggest", "resume:5"]);
  });

  it("goes on in the browser when the connector is missing", async () => {
    (await start()).state.host = () => null;
    expect((await determine()).slice(-2)).toEqual(["suggest", "resume:5"]);
  });

  it("goes to Downdeck also when that must be started first, but only once a minute", async () => {
    const { state } = await start();
    state.host = offline({ starts: true });
    expect(await determine()).toEqual([
      "pause:5", "enqueue", "start_daemon", "enqueue", "confirm", "confirm", "cancel:5", "erase:5", "suggest",
    ]);
    // The person stops it.
    state.host = offline();
    state.calls.length = 0;
    expect(await determine()).toEqual(["pause:5", "enqueue", "suggest", "resume:5"]);
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 60_000);
    state.calls.length = 0;
    expect(await determine()).toEqual(["pause:5", "enqueue", "start_daemon", "suggest", "resume:5"]);
  });

  it.each([
    ["too small", { totalBytes: 100 }],
    ["of unknown size", { totalBytes: 0 }],
    ["already gone", { state: "complete" }],
  ])("is left alone when it is %s", async (_, over) => {
    (await start()).state.host = takes("yes");
    expect(await determine(item(over))).toEqual(["suggest"]);
  });

  it("is left alone while capture is off", async () => {
    const { state } = await start();
    state.host = takes("yes");
    await send({ type: "toggle_capture", enabled: false }, OWN);
    expect(await determine()).toEqual(["suggest"]);
  });

  it("is left alone after a POST, also when the worker slept before or after it", async () => {
    const request = (url: string, method: string) =>
      fake.now.browser.webRequest.onBeforeRequest.fire({ url, method, tabId: 7, requestId: method });
    const { browser } = await start({ wake: () => request(FILE, "POST") });
    await start({ stored: browser.storage.session.data, wake: () => request("https://example.com/", "GET") });
    fake.now.state.host = takes("yes");
    expect(await determine()).toEqual(["suggest"]);

    const earlier = await start({ wake: () => request("https://example.com/", "GET") });
    await start({ stored: earlier.browser.storage.session.data, wake: () => request(FILE, "POST") });
    fake.now.state.host = takes("yes");
    expect(await determine()).toEqual(["suggest"]);
  });
});

it("uses onCreated in Firefox, which has no such event", async () => {
  const { state, browser } = await start({ browserName: "firefox" });
  state.host = takes("yes");
  state.downloads = [item()];
  expect(browser.downloads.onDeterminingFilename.listeners).toEqual([]);
  browser.downloads.onCreated.fire(item());
  // Firefox would ask the server again after a pause, so there is none.
  await vi.waitFor(() => expect(state.calls).toEqual(["enqueue", "confirm", "confirm", "cancel:5", "erase:5"]));
});

const grant = async (allUrls = true) => {
  const { state, browser } = fake.now;
  state.allUrls = allUrls;
  (allUrls ? browser.permissions.onAdded : browser.permissions.onRemoved).fire({ origins: ["<all_urls>"] });
  await settle();
};
const scripts = () => fake.now.state.scripts.map(({ js }) => String(js));

describe("Alt and a click", () => {
  it("leaves one download to the browser, and not the next", async () => {
    (await start()).state.host = takes("yes");
    await send({ type: "skip_next" }, PAGE);
    expect(await determine()).toEqual(["suggest"]);
    expect(await determine()).not.toEqual(["suggest"]);
  });

  it("lasts for a short time only", async () => {
    (await start()).state.host = takes("yes");
    await send({ type: "skip_next" }, PAGE);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(now + 20_000);
    expect(await determine()).not.toEqual(["suggest"]);
    clock.mockRestore();
  });

  it("is noticed in the pages while downloads are captured", async () => {
    const { state } = await start();
    await grant();
    expect(state.scripts).toContainEqual({
      id: "downdeck-skip-key",
      js: ["skip-key.js"],
      matches: ["<all_urls>"],
      allFrames: true,
      runAt: "document_start",
      persistAcrossSessions: true,
    });
    expect(state.calls).toContain("inject:7:/skip-key.js");
    await send({ type: "toggle_capture", enabled: false }, OWN);
    expect(scripts()).toEqual(["video-button.js"]);
    await send({ type: "toggle_capture", enabled: true }, OWN);
    expect(scripts()).toEqual(["video-button.js", "skip-key.js"]);
  });
});

describe("the button on videos", () => {

  it("comes with the access to the sites, also into open tabs, and goes with it", async () => {
    const { state, browser } = await start();
    expect(state.scripts).toEqual([]);
    const before = browser.webRequest.onHeadersReceived.listeners.length;
    const remove = vi.spyOn(browser.webRequest.onHeadersReceived, "removeListener");
    await grant();
    expect(state.scripts[0]).toMatchObject(
      { js: ["video-button.js"], matches: ["<all_urls>"], allFrames: true, runAt: "document_idle", persistAcrossSessions: true },
    );
    expect(state.scripts[0]!.excludeMatches).toBeUndefined();
    expect(state.calls).toContain("inject:7:/video-button.js");
    // A listener from before the grant would get no event.
    expect(remove).toHaveBeenCalledTimes(1);
    expect(browser.webRequest.onHeadersReceived.listeners).toHaveLength(before);
    await grant(false);
    expect(state.scripts).toEqual([]);
  });

  it("follows its switch", async () => {
    await start();
    await grant();
    await send({ type: "toggle_video_button", enabled: false }, OWN);
    expect(scripts()).toEqual(["skip-key.js"]);
    expect(await send({ type: "video_offer", src: FILE }, PAGE)).toEqual({ offer: null });
    await send({ type: "toggle_video_button", enabled: true }, OWN);
    expect(scripts()).toContain("video-button.js");
    expect(await send({ type: "video_offer", src: FILE }, PAGE)).toEqual({ offer: "file" });
  });

  it("sends a plain file with one click, with the page as its referrer", async () => {
    const { state } = await start();
    await grant();
    let sent: unknown;
    state.host = (request) => {
      sent = request.items;
      return takes()(request);
    };
    expect(await send({ type: "video_save", src: "https://cdn.example.com/clip.mp4" }, PAGE)).toMatchObject({ text: "Sent to Downdeck" });
    expect(sent).toEqual([
      {
        url: "https://cdn.example.com/clip.mp4",
        referrer: PAGE.url,
        filename_hint: "clip.mp4",
        consent: { cookies: false, authorization: false },
      },
    ]);
  });

  it("opens the choice for a stream that was found in the tab, or sends page media to the daemon", async () => {
    const { state, browser } = await start();
    await grant();
    expect(await send({ type: "video_offer" }, PAGE)).toEqual({ offer: "media" });
    let mediaReq: Record<string, unknown> | undefined;
    state.host = (request) => {
      if (request.op === "enqueue_media") {
        mediaReq = request;
        return { v: 1, rid: request.rid, ok: true, id: "m1", state: "Running" };
      }
      return takes()(request);
    };
    const ytSender = { ...PAGE, url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ" };
    expect(await send({ type: "video_save", choice: { kind: "media" } }, ytSender)).toMatchObject({ text: "Sent to Downdeck" });
    expect(mediaReq).toMatchObject({ op: "enqueue_media", url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ" });

    browser.webRequest.onHeadersReceived.fire({ tabId: 7, url: "https://cdn.example.com/m.m3u8", statusCode: 200 });
    await settle();
    expect(await send({ type: "video_offer" }, PAGE)).toEqual({ offer: "choose" });
    expect(await send({ type: "video_save" }, PAGE)).toEqual({ offer: "choose" });
    expect(state.calls).not.toContain("popup");
  });

  it("lists the qualities of a stream of its frame, and sends the chosen one", async () => {
    const { state, browser } = await start();
    await grant();
    const sent: Array<Record<string, unknown>> = [];
    state.host = (request) => {
      sent.push(request);
      if (request.op !== "inspect_stream") return { id: "s1", state: "Running" };
      const variants = String(request.url).includes("master") ? [{ id: 1, height: 720, bandwidth: 2_000_000, supported: true }] : [];
      return { supported: true, drm_status: "clear", duration_ms: 60_000, variants, audio: [] };
    };
    const saw = (url: string, frameId = 0) => browser.webRequest.onHeadersReceived.fire({ tabId: 7, frameId, url, statusCode: 200 });
    saw("https://cdn.example.com/master.m3u8");
    saw("https://cdn.example.com/720.m3u8");
    saw("https://ads.example.com/master.m3u8", 4);
    await settle();
    const list = (await send({ type: "video_qualities" }, { ...PAGE, frameId: 0 })) as { rows: Array<{ label: string; pick: object }> };
    expect(list.rows.map((row) => row.label)).toEqual(["720p"]);
    expect(await send({ type: "video_save", choice: list.rows[0]!.pick }, { ...PAGE, frameId: 0 })).toEqual({ ok: true, text: "Sent to Downdeck" });
    expect(sent.at(-1)).toMatchObject({ op: "enqueue_stream", url: "https://cdn.example.com/master.m3u8", variant_id: 1 });
    expect(sent.filter(({ op }) => op === "inspect_stream")).toHaveLength(2);
  });

  it("stays hidden on a site until the person shows it again, also after a change of old settings", async () => {
    await start();
    await grant();
    const watch = { ...PAGE, url: "https://www.example.com/watch", tab: { id: 7, url: "https://www.example.com/watch" } };
    const old = await send({ type: "toggle_capture", enabled: true }, OWN);
    // Both at once: neither may undo the other.
    await Promise.all([send({ type: "video_mute_host" }, watch), send({ type: "toggle_capture", enabled: false }, OWN)]);
    expect(await send({ type: "video_offer", src: FILE }, watch)).toEqual({ offer: null });
    expect(await send({ type: "save_settings", settings: old }, OWN)).toMatchObject({
      captureEnabled: true,
      videoButtonMutedHosts: ["www.example.com"],
    });
    expect(await send({ type: "unmute_video_host", host: "example.com" }, OWN)).toMatchObject({ videoButtonMutedHosts: [] });
    expect(await send({ type: "video_offer", src: FILE }, watch)).toEqual({ offer: "file" });
  });

  it("gets nothing else from the background page", async () => {
    await start();
    await grant();
    for (const message of [
      { type: "get_snapshot" },
      { type: "toggle_capture", enabled: false },
      { type: "send_stream", tabId: 7, url: FILE },
      { type: "video_save", src: "file:///c:/secret.txt" },
    ]) {
      expect(await send(message, PAGE), message.type).toBe("ignored");
    }
    for (const sender of [{ ...PAGE, id: "other" }, { id: "ext", url: PAGE.url }]) {
      expect(await send({ type: "video_offer", src: FILE }, sender)).toBe("ignored");
    }
  });
});

describe("the start of Downdeck", () => {
  const starts = () => fake.now.state.calls.filter((call) => call === "start_daemon").length;

  it.each(["onStartup", "onInstalled"] as const)("comes with %s, once", async (name) => {
    const { state, browser } = await start();
    state.host = offline({ starts: true });
    browser.runtime[name].fire({ reason: "install" });
    await vi.waitFor(() => expect(state.calls.filter((call) => call === "status")).toHaveLength(1));
    browser.runtime[name].fire({ reason: "install" });
    await settle();
    expect(starts()).toBe(1);
  });

  it("does not come without automatic capture, nor when it runs or the connector is missing", async () => {
    const { state, browser } = await start();
    for (const host of [offline({ running: true }), () => null]) {
      state.host = host;
      browser.runtime.onStartup.fire();
      await settle();
    }
    state.host = offline({ starts: true });
    await send({ type: "toggle_capture", enabled: false }, OWN);
    browser.runtime.onStartup.fire();
    await settle();
    state.allUrls = true;
    expect(await send({ type: "video_save", src: FILE }, PAGE)).toMatchObject({ text: expect.stringContaining("Downdeck is not running.") });
    // The same for the video of a page, which goes another way.
    expect(await send({ type: "video_qualities" }, PAGE)).toMatchObject({ rows: [], error: expect.stringContaining("Downdeck is not running.") });
    expect(await send({ type: "video_save", choice: { kind: "media" } }, PAGE)).toMatchObject({ ok: false });
    expect(starts()).toBe(0);
  });

  it("comes with a click on the button of a video", async () => {
    const { state } = await start();
    state.allUrls = true;
    state.host = offline({ starts: true });
    expect(await send({ type: "video_save", src: FILE }, PAGE)).toMatchObject({ text: "Sent to Downdeck" });
    expect(state.calls).toEqual(["enqueue", "start_daemon", "enqueue"]);
  });

  it("comes with every right click, also when capture is off", async () => {
    const { state, browser } = await start();
    await send({ type: "toggle_capture", enabled: false }, OWN);
    for (let click = 0; click < 2; click += 1) {
      state.host = offline({ starts: true });
      state.calls.length = 0;
      browser.contextMenus.onClicked.fire({ menuItemId: "downdeck_menu_download", linkUrl: FILE }, PAGE.tab);
      await vi.waitFor(() => expect(state.calls).toEqual(["enqueue", "start_daemon", "enqueue"]));
    }
  });

  it("comes with the links of LinkGrabber", async () => {
    const { state } = await start();
    state.host = offline({ starts: true });
    const items = [{ url: FILE, host: "cdn.example.com", text: "", filename: "" }];
    expect(await send({ type: "linkgrabber_send", items }, OWN)).toMatchObject({ accepted: 1 });
    expect(state.calls).toEqual(["enqueue", "start_daemon", "enqueue"]);
  });
});

describe("the settings", () => {
  it("are out of reach for the script on pages", async () => {
    const { state } = await start();
    expect(state.access).toEqual([{ accessLevel: "TRUSTED_CONTEXTS" }]);
  });
});

describe("the welcome page", () => {
  it("opens once, after the first installation", async () => {
    const { state, browser } = await start();
    browser.runtime.onInstalled.fire({ reason: "update" });
    await settle();
    expect(state.calls).toEqual([]);
    browser.runtime.onInstalled.fire({ reason: "install" });
    await settle();
    expect(state.calls.filter((call) => call.startsWith("tab:"))).toEqual(["tab:chrome-extension://ext/welcome.html"]);
  });
});

describe("the list of detected videos", () => {
  const KEY = "downdeck_streams_v1";
  const saved = () => new Promise((resolve) => setTimeout(resolve, 230));
  const video = (tabId: number) => ({ tabId, url: `https://example.com/${tabId}.m3u8`, kind: "hls" });

  it("is written after a new address only when that tab had a video", async () => {
    const { browser } = await start({ stored: { [KEY]: { entries: [video(7), video(8)] } } });
    const set = vi.spyOn(browser.storage.session, "set");
    browser.tabs.onUpdated.fire(9, { url: "https://example.com/" });
    await saved();
    expect(set.mock.calls.filter(([values]) => KEY in values)).toEqual([]);
    browser.tabs.onUpdated.fire(7, { url: "https://example.com/" });
    await saved();
    expect(browser.storage.session.data[KEY]).toEqual({ entries: [video(8)] });
  });
});
