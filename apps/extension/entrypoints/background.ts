import { defineBackground } from "wxt/utils/define-background";
import { browser } from "wxt/browser";
import { NOT_DONE } from "../src/lib/ask";
import { badgeTitle, computeBadge, type BadgeMark } from "../src/lib/badge";
import { classify, parseHttpUrl } from "../src/lib/classify";
import { collectLinksFromDocument, makeSessionCaptureKey } from "../src/lib/collector";
import { readConsentedHeaders } from "../src/lib/credentials";
import { reloadIfOutdated } from "../src/lib/freshCode";
import { executeHandoff } from "../src/lib/handoff";
import { sendLinkGrabberBatches, type GrabberItem } from "../src/lib/linkgrabber";
import {
  emptyMethodCache,
  METHOD_CACHE_KEY,
  recordBeforeRedirect,
  recordBeforeRequest,
} from "../src/lib/methodCache";
import { NativeClientError, NativePortClient, type NativeEventMessage, type NativeReply } from "../src/lib/nativePort";
import {
  BYPASS_NEXT_KEY,
  defaultSettings,
  normalizeHost,
  ONE_SHOT_BYPASS_MS,
  sanitizeSettings,
  SETTINGS_STORAGE_KEY,
} from "../src/lib/settings";
import {
  ARMED_REFRESH_KEY,
  armRefreshState,
  executeSmartRefresh,
  isArmedRefreshActive,
  matchesArmedDownload,
  validateRefreshReferrer,
  type ArmedRefreshState,
} from "../src/lib/smartRefresh";
import {
  attachStreamInspection,
  canSendStream,
  classifyStreamResponse,
  describeVideo,
  emptyStreamStore,
  evictTabStreams,
  getTabStreams,
  isSegmented,
  recordStreamEntry,
  STREAM_CACHE_KEY,
  type DetectedStream,
  type StreamStoreState,
} from "../src/lib/streamSniffer";
import {
  choiceId,
  cleanTitle,
  enqueueStreamPayload,
  fileNameHint,
  OPEN_PICKER_COMMAND,
  OPEN_PICKER_KEY,
  readInspection,
  STREAM_FAILURE_TEXT,
  STREAM_REQUEST_TIMEOUT_MS,
  streamFailure,
  type StreamFailure,
} from "../src/lib/streamPicker";
import type {
  AttentionSummary,
  ConnectionState,
  DownloadLike,
  ExtensionSettings,
  HandoffLogEntry,
  HostStatusSnapshot,
  MethodCacheState,
  RecentHandoff,
  StatusSummary,
} from "../src/lib/types";
import {
  offerVideo,
  readVideoMessage,
  VIDEO_SCRIPT_FILE,
  VIDEO_SCRIPT_ID,
  type VideoMessage,
} from "../src/lib/videoOffer";

const ALARM_NAME = "downdeck_status_tick";
const MAX_LOG_ENTRIES = 50;
const MAX_RECENT_ITEMS = 5;
const HANDOFF_LOG_KEY = "downdeck_handoff_log_v1";
const RECENT_KEY = "downdeck_recent_v1";
const PENDING_TRUST_KEY = "downdeck_pending_trust_host";
const PAUSED_KEY = "downdeck_paused_v1";
const AUTO_START_KEY = "downdeck_auto_start_v1";
const AUTO_START_EVERY_MS = 60_000;
const MENU_DOWNLOAD = "downdeck_menu_download";
const MENU_DOWNLOAD_CREDS = "downdeck_menu_download_creds";
const MENU_CAPTURE_PAGE = "downdeck_menu_capture_page";
const MENU_CAPTURE_SEL = "downdeck_menu_capture_selection";
const MENU_REFRESH = "downdeck_menu_refresh";

let inFlightHandoffs = 0;
const openPopupPorts = new Set<{ postMessage(msg: unknown): void; disconnect(): void }>();
let badgeResetTimer: ReturnType<typeof setTimeout> | null = null;
let badgeMark: BadgeMark = null;
let badgeRun = 0;
let cachedConnection: ConnectionState = "unknown";
let cachedDaemonVersion: string | undefined;
let cachedHostVersion: string | undefined;
let cachedAttention: AttentionSummary[] = [];
let cachedStatus: StatusSummary = {
  activeDownloads: 0,
  queued: 0,
  globalBps: 0,
  awaitingRefresh: 0,
};
let cacheWriteChain: Promise<void> = Promise.resolve();
let pausedChain: Promise<void> = Promise.resolve();
let autoStarting: Promise<boolean> | null = null;
let videoButtonChain: Promise<void> = Promise.resolve();
let memoryMethodCache: MethodCacheState = emptyMethodCache();
let methodCacheReady: Promise<void> = Promise.resolve();
let memoryStreamStore: StreamStoreState = emptyStreamStore();
let streamStoreSaveTimer: ReturnType<typeof setTimeout> | null = null;
let streamStoreReady: Promise<unknown> = Promise.resolve();

const nativeClient = new NativePortClient({
  connect: (hostName) => browser.runtime.connectNative(hostName),
  getLastError: () => browser.runtime.lastError?.message,
  onEvent: (evt) => handleNativeEvent(evt),
  onDisconnect: () => {
    if (cachedConnection === "connected") cachedConnection = "host_missing";
    void updateBadge("error");
  },
  onVersionMismatch: () => {
    cachedConnection = "update_required";
    void updateBadge("error");
  },
});

async function loadSettings(): Promise<ExtensionSettings> {
  try {
    const res = await browser.storage.local.get(SETTINGS_STORAGE_KEY);
    return sanitizeSettings(res[SETTINGS_STORAGE_KEY]);
  } catch {
    return defaultSettings();
  }
}

async function saveSettings(next: ExtensionSettings): Promise<ExtensionSettings> {
  const clean = sanitizeSettings(next);
  await browser.storage.local.set({ [SETTINGS_STORAGE_KEY]: clean });
  await syncAlarm(clean.alarmPeriodSecs);
  return clean;
}

async function loadBypassNextUntil(): Promise<number> {
  try {
    const res = await browser.storage.session.get(BYPASS_NEXT_KEY);
    const v = res[BYPASS_NEXT_KEY];
    return typeof v === "number" ? v : 0;
  } catch {
    return 0;
  }
}

async function loadMethodCache(): Promise<void> {
  try {
    const res = await browser.storage.session.get(METHOD_CACHE_KEY);
    const raw = res[METHOD_CACHE_KEY] as MethodCacheState | undefined;
    if (raw && typeof raw === "object" && raw.entries && Array.isArray(raw.order)) {
      memoryMethodCache = raw;
    }
  } catch {
    // Start with an empty cache if storage.session is unavailable.
  }
}

/** A worker that has just started reads the stored entries first, so that no request gets lost. */
function updateMethodCache(change: (state: MethodCacheState) => MethodCacheState): void {
  void methodCacheReady.then(() => {
    const snapshot = (memoryMethodCache = change(memoryMethodCache));
    cacheWriteChain = cacheWriteChain
      .then(() => browser.storage.session.set({ [METHOD_CACHE_KEY]: snapshot }))
      .catch(() => {});
  });
}

async function loadPausedIds(): Promise<number[]> {
  const res = await browser.storage.session.get(PAUSED_KEY).catch(() => ({}) as Record<string, unknown>);
  const ids = res[PAUSED_KEY];
  return Array.isArray(ids) ? ids.filter((id): id is number => typeof id === "number") : [];
}

/** Notes which browser downloads this extension has paused, for `resumeLeftBehind`. */
function notePaused(id: number, paused: boolean): Promise<void> {
  pausedChain = pausedChain
    .then(async () => {
      const others = (await loadPausedIds()).filter((other) => other !== id);
      await browser.storage.session.set({ [PAUSED_KEY]: paused ? [...others, id] : others });
    })
    .catch(() => {});
  return pausedChain;
}

/** The browser can end the worker during a hand-off. A download that it had paused goes on. */
function resumeLeftBehind(): void {
  pausedChain = pausedChain
    .then(async () => {
      const ids = await loadPausedIds();
      if (ids.length === 0) return;
      await browser.storage.session.remove(PAUSED_KEY);
      await Promise.all(ids.map((id) => browser.downloads.resume(id).catch(() => {})));
    })
    .catch(() => {});
}

async function loadLog(): Promise<HandoffLogEntry[]> {
  try {
    const res = await browser.storage.session.get(HANDOFF_LOG_KEY);
    return Array.isArray(res[HANDOFF_LOG_KEY]) ? (res[HANDOFF_LOG_KEY] as HandoffLogEntry[]) : [];
  } catch {
    return [];
  }
}

async function appendLog(entry: HandoffLogEntry): Promise<void> {
  const prev = await loadLog();
  const next = [entry, ...prev].slice(0, MAX_LOG_ENTRIES);
  await browser.storage.session.set({ [HANDOFF_LOG_KEY]: next }).catch(() => {});
  if (entry.authPromptHost) {
    await browser.storage.session
      .set({ [PENDING_TRUST_KEY]: entry.authPromptHost })
      .catch(() => {});
  }
}

async function loadRecent(): Promise<RecentHandoff[]> {
  try {
    const res = await browser.storage.session.get(RECENT_KEY);
    return Array.isArray(res[RECENT_KEY]) ? (res[RECENT_KEY] as RecentHandoff[]) : [];
  } catch {
    return [];
  }
}

async function appendRecent(item: RecentHandoff): Promise<void> {
  const prev = await loadRecent();
  const next = [item, ...prev.filter((r) => r.id !== item.id)].slice(0, MAX_RECENT_ITEMS);
  await browser.storage.session.set({ [RECENT_KEY]: next }).catch(() => {});
}

async function hasOptionalPermissions(): Promise<{ allUrls: boolean; cookies: boolean }> {
  try {
    const [allUrls, cookies] = await Promise.all([
      browser.permissions.contains({ origins: ["<all_urls>"] }),
      browser.permissions.contains({ permissions: ["cookies"] }),
    ]);
    return { allUrls, cookies };
  } catch {
    return { allUrls: false, cookies: false };
  }
}

/** Puts the button script into the pages, or takes it out, as the setting and the site access say. */
function syncVideoButton(): Promise<void> {
  videoButtonChain = videoButtonChain
    .then(async () => {
      const [settings, { allUrls }, registered] = await Promise.all([
        loadSettings(),
        hasOptionalPermissions(),
        browser.scripting.getRegisteredContentScripts({ ids: [VIDEO_SCRIPT_ID] }),
      ]);
      const wanted = settings.videoButton && allUrls;
      if (wanted === registered.length > 0) return;
      if (!wanted) {
        // A page that is open keeps the script, but it gets no offer any more.
        await browser.scripting.unregisterContentScripts({ ids: [VIDEO_SCRIPT_ID] });
        return;
      }
      await browser.scripting.registerContentScripts([
        {
          id: VIDEO_SCRIPT_ID,
          js: [VIDEO_SCRIPT_FILE],
          matches: ["<all_urls>"],
          allFrames: true,
          runAt: "document_idle",
          persistAcrossSessions: true,
        },
      ]);
      const open = await browser.tabs.query({ url: "<all_urls>", discarded: false });
      await Promise.all(
        open.map(({ id }) =>
          // Some pages, such as those of the extension store, refuse every script.
          browser.scripting
            .executeScript({ target: { tabId: id ?? -1, allFrames: true }, files: [`/${VIDEO_SCRIPT_FILE}`] })
            .catch(() => {}),
        ),
      );
    })
    .catch(() => {});
  return videoButtonChain;
}

/** Shows a capture result, or clears the last one. */
async function updateBadge(mark: BadgeMark = null): Promise<void> {
  if (badgeResetTimer !== null) {
    clearTimeout(badgeResetTimer);
    badgeResetTimer = null;
  }
  badgeMark = mark;
  if (mark === "ok") {
    // The application has just accepted something.
    cachedConnection = "connected";
    badgeResetTimer = setTimeout(() => {
      badgeResetTimer = null;
      void updateBadge();
    }, 3_000);
  }
  await renderBadge();
}

/** Draws the badge again, for example for another tab, and keeps a mark that is being shown. */
async function renderBadge(): Promise<void> {
  const mine = ++badgeRun;
  const [settings, store, tabId] = await Promise.all([
    loadSettings(),
    loadStreamStore(),
    activeTabId(),
  ]);
  // A newer run has read newer values.
  if (mine !== badgeRun) return;
  const input = {
    mark: badgeMark,
    connection: cachedConnection,
    captureEnabled: settings.captureEnabled,
    streamCount: tabId >= 0 ? getTabStreams(store, tabId).length : 0,
    awaitingRefresh: cachedStatus.awaitingRefresh,
  };
  const view = computeBadge(input);
  await browser.action.setTitle({ title: badgeTitle(input) }).catch(() => {});
  await browser.action.setBadgeText({ text: view.text }).catch(() => {});
  if (view.color) {
    await browser.action.setBadgeBackgroundColor({ color: view.color }).catch(() => {});
  }
}

/** Needs no permission: only the id is read. */
async function activeTabId(): Promise<number> {
  try {
    const [tab] = await browser.tabs.query({ active: true, lastFocusedWindow: true });
    return tab?.id ?? -1;
  } catch {
    return -1;
  }
}

function broadcastToPopups(msg: Record<string, unknown>): void {
  for (const port of openPopupPorts) {
    try {
      port.postMessage(msg);
    } catch {
      openPopupPorts.delete(port);
    }
  }
}

function detectClientKind(): "firefox" | "chrome" {
  const manifest = browser.runtime.getManifest() as {
    browser_specific_settings?: { gecko?: unknown };
  };
  return manifest.browser_specific_settings?.gecko ? "firefox" : "chrome";
}

function handleNativeEvent(evt: NativeEventMessage): void {
  if (evt.event === "daemon_state") {
    cachedConnection = evt.state === "online" ? "connected" : "daemon_offline";
    broadcastToPopups({ type: "daemon_state", connection: cachedConnection });
    void updateBadge();
  } else if (evt.event === "summary") {
    cachedStatus = {
      ...cachedStatus,
      activeDownloads: typeof evt.active === "number" ? evt.active : cachedStatus.activeDownloads,
      globalBps: typeof evt.global_bps === "number" ? evt.global_bps : cachedStatus.globalBps,
    };
    broadcastToPopups({ type: "summary", status: cachedStatus });
  } else if (evt.event === "attention") {
    cachedAttention = Array.isArray(evt.items) ? (evt.items as AttentionSummary[]) : [];
    cachedStatus = {
      ...cachedStatus,
      awaitingRefresh: typeof evt.count === "number" ? evt.count : cachedAttention.length,
    };
    broadcastToPopups({
      type: "attention",
      attention: cachedAttention,
      awaitingRefresh: cachedStatus.awaitingRefresh,
    });
    void updateBadge();
  }
}

async function probeHostStatus(withSubscribe = false): Promise<void> {
  try {
    const hello = await nativeClient.request(
      "hello",
      { client: { kind: detectClientKind(), ext_version: browser.runtime.getManifest().version } },
      2_000,
    );
    cachedHostVersion = typeof hello.host_version === "string" ? hello.host_version : undefined;
    const daemon = hello.daemon as { state?: string; version?: string } | undefined;
    if (daemon?.state === "online") {
      cachedConnection = "connected";
      cachedDaemonVersion = daemon.version;
      const st = await nativeClient.request("status", {}, 2_000);
      cachedStatus = {
        activeDownloads: typeof st.active_downloads === "number" ? st.active_downloads : 0,
        queued: typeof st.queued === "number" ? st.queued : 0,
        globalBps: typeof st.global_bps === "number" ? st.global_bps : 0,
        awaitingRefresh: typeof st.awaiting_refresh === "number" ? st.awaiting_refresh : 0,
        maxConcurrent: typeof st.max_concurrent === "number" ? st.max_concurrent : undefined,
      };
      if (cachedStatus.awaitingRefresh > 0) {
        const attn = await nativeClient.request("list_attention", {}, 2_000);
        cachedAttention = Array.isArray(attn.items) ? (attn.items as AttentionSummary[]) : [];
      } else {
        cachedAttention = [];
      }
      if (withSubscribe) {
        await nativeClient.request("subscribe", {}, 2_000).catch(() => {});
      }
    } else {
      cachedConnection = "daemon_offline";
      cachedDaemonVersion = undefined;
    }
  } catch (err) {
    if (err instanceof NativeClientError && err.code === "unsupported_version") {
      cachedConnection = "update_required";
    } else if (err instanceof NativeClientError && err.code === "daemon_offline") {
      cachedConnection = "daemon_offline";
    } else {
      cachedConnection = "host_missing";
    }
  }
  await updateBadge();
}

async function startDaemon(): Promise<boolean> {
  await nativeClient.request("start_daemon", {}, 5_000);
  return true;
}

/**
 * Starts Downdeck when nobody asked for it, because after a start of the computer it does not run yet.
 * Only for automatic capture, and at most once a minute: the person can have stopped it on purpose.
 */
function autoStart(): Promise<boolean> {
  // Downloads that come at the same time wait for the same start.
  autoStarting ??= (async () => {
    if (!(await loadSettings()).captureEnabled) return false;
    const now = Date.now();
    const last = (await browser.storage.session.get(AUTO_START_KEY))[AUTO_START_KEY];
    if (typeof last === "number" && now - last < AUTO_START_EVERY_MS) return false;
    await browser.storage.session.set({ [AUTO_START_KEY]: now });
    return await startDaemon();
  })()
    .catch(() => false)
    .finally(() => (autoStarting = null));
  return autoStarting;
}

async function startWithBrowser(): Promise<void> {
  await probeHostStatus();
  if (cachedConnection === "daemon_offline" && (await autoStart())) await probeHostStatus();
}

/**
 * Sends a new download. When Downdeck does not run, it starts it and tries one more time. `start` is
 * `startDaemon` for the menu and LinkGrabber, which work also while capture is off.
 */
async function requestStarting(
  op: string,
  payload: Record<string, unknown>,
  timeoutMs: number,
  onLate?: (reply: NativeReply) => void,
  start: () => Promise<boolean> = autoStart,
): Promise<NativeReply> {
  try {
    return await nativeClient.request(op, payload, timeoutMs, onLate);
  } catch (err) {
    const offline = err instanceof NativeClientError && err.code === "daemon_offline";
    if (!offline || !(await start().catch(() => false))) throw err;
    return await nativeClient.request(op, payload, timeoutMs, onLate);
  }
}

async function buildSnapshot(): Promise<HostStatusSnapshot> {
  const [settings, perms, log, recent, bypassNextUntil, trustRes] = await Promise.all([
    loadSettings(),
    hasOptionalPermissions(),
    loadLog(),
    loadRecent(),
    loadBypassNextUntil(),
    browser.storage.session.get(PENDING_TRUST_KEY).catch(() => ({} as Record<string, unknown>)),
  ]);
  const pendingTrustHost =
    typeof trustRes[PENDING_TRUST_KEY] === "string"
      ? (trustRes[PENDING_TRUST_KEY] as string)
      : undefined;
  return {
    connection: cachedConnection,
    daemonVersion: cachedDaemonVersion,
    hostVersion: cachedHostVersion,
    status: cachedStatus,
    attention: cachedAttention,
    recent,
    log,
    pendingTrustHost,
    bypassNextUntil,
    permissionsGranted: perms,
    settings,
  };
}

async function syncAlarm(periodSecs: number): Promise<void> {
  const periodInMinutes = Math.max(0.5, periodSecs / 60);
  await browser.alarms.create(ALARM_NAME, { periodInMinutes }).catch(() => {});
}

type RequestListener = Parameters<typeof browser.webRequest.onBeforeRequest.addListener>[0];
type RedirectListener = Parameters<typeof browser.webRequest.onBeforeRedirect.addListener>[0];
type HeadersListener = Parameters<typeof browser.webRequest.onHeadersReceived.addListener>[0];

const onRequest: RequestListener = ({ url, method, tabId, requestId }) => {
  const now = Date.now();
  updateMethodCache((state) => recordBeforeRequest(state, { url, method, tabId, requestId }, now));
  return undefined;
};

const onRedirect: RedirectListener = ({ url, redirectUrl, method, tabId, requestId }) => {
  const now = Date.now();
  updateMethodCache((state) =>
    recordBeforeRedirect(state, { url, redirectUrl, method, tabId, requestId }, now),
  );
};

/** Network-free tab-scoped stream sniffer. */
const onHeaders: HeadersListener = (details) => {
  const detected = classifyStreamResponse({
    tabId: details.tabId,
    url: details.url,
    statusCode: details.statusCode,
    responseHeaders: details.responseHeaders,
    documentUrl: (details as { documentUrl?: string }).documentUrl,
    initiator: (details as { initiator?: string }).initiator,
  });
  if (detected) addStream(detected);
  return undefined;
};

/**
 * The browser reports only requests to sites that the person allows. Listeners from before a new
 * permission stay without events, so this removes them and adds them again.
 */
function listenToRequests(): void {
  const { onBeforeRequest, onBeforeRedirect, onHeadersReceived } = browser.webRequest;
  onBeforeRequest.removeListener(onRequest);
  onBeforeRedirect.removeListener(onRedirect);
  onHeadersReceived.removeListener(onHeaders);
  const urls = ["<all_urls>"];
  onBeforeRequest.addListener(onRequest, { urls, types: ["main_frame", "sub_frame", "other"] });
  onBeforeRedirect.addListener(onRedirect, { urls, types: ["main_frame", "sub_frame", "other"] });
  onHeadersReceived.addListener(
    onHeaders,
    { urls, types: ["xmlhttprequest", "media", "other", "sub_frame"] },
    ["responseHeaders"],
  );
}

function addStream(stream: DetectedStream): void {
  // A worker that has just started reads the stored entries before it adds to them.
  void streamStoreReady.then(() => {
    memoryStreamStore = recordStreamEntry(memoryStreamStore, stream);
    persistStreamStore();
    void renderBadge();
  });
}

function persistStreamStore(): void {
  if (streamStoreSaveTimer) return;
  streamStoreSaveTimer = setTimeout(() => {
    streamStoreSaveTimer = null;
    void browser.storage.session.set({ [STREAM_CACHE_KEY]: memoryStreamStore }).catch(() => {});
  }, 200);
}

async function loadStreamStore(): Promise<StreamStoreState> {
  // Memory is newer than storage while a write is waiting.
  if (streamStoreSaveTimer) return memoryStreamStore;
  const before = memoryStreamStore;
  try {
    const res = await browser.storage.session.get(STREAM_CACHE_KEY);
    const raw = res[STREAM_CACHE_KEY] as StreamStoreState | undefined;
    // Also newer when it has changed during a slow read.
    if (raw && Array.isArray(raw.entries) && memoryStreamStore === before) {
      memoryStreamStore = raw;
    }
  } catch {
    // Keep in-memory state on session read errors.
  }
  return memoryStreamStore;
}

async function forgetTabStreams(tabId: number): Promise<void> {
  await streamStoreReady;
  memoryStreamStore = evictTabStreams(memoryStreamStore, tabId);
  persistStreamStore();
  await renderBadge();
}

/** Opens the popup in its stream picker, or the same page in a small window. */
function openStreamPicker(tab?: { id?: number }): void {
  // `openPopup` comes first and without waiting: Firefox accepts it only while the key press is
  // being handled.
  void browser.storage.session.set({ [OPEN_PICKER_KEY]: Date.now() }).catch(() => {});
  let opened: Promise<void>;
  try {
    opened = Promise.resolve(browser.action.openPopup());
  } catch {
    opened = Promise.reject(new Error("openPopup is not available"));
  }
  void opened.catch(async () => {
    await browser.storage.session.remove(OPEN_PICKER_KEY).catch(() => {});
    const tabId = tab?.id ?? (await activeTabId());
    const url = `${browser.runtime.getURL("/popup.html")}#picker=${tabId}`;
    await browser.windows
      .create({ url, type: "popup", width: 380, height: 560 })
      .catch(() => browser.tabs.create({ url }).catch(() => {}));
  });
}

/** Headers for a stream: only what the user's trusted-site rules already allow. */
async function streamCredentials(url: URL, tabId: number) {
  return await readHeadersHelper(
    url.href,
    url.hostname.toLowerCase(),
    { id: -1, url: url.href },
    tabId,
    await loadSettings(),
  );
}

/** Asks the daemon, through the native host, what a stream offers. */
async function inspectStream(tabId: number, rawUrl: string): Promise<Record<string, unknown>> {
  const parsed = parseHttpUrl(rawUrl);
  const entry = getTabStreams(await loadStreamStore(), tabId).find((s) => s.url === rawUrl);
  if (!parsed || !entry) return { ok: false, error: "failed" };
  try {
    const creds = await streamCredentials(parsed, tabId);
    const reply = await nativeClient.request(
      "inspect_stream",
      {
        url: parsed.href,
        referrer: entry.referrer ?? null,
        headers: creds.headers ?? null,
        consent: creds.consent,
      },
      STREAM_REQUEST_TIMEOUT_MS,
    );
    const inspection = readInspection(reply);
    if (!inspection) return { ok: false, error: "update_app" };
    memoryStreamStore = attachStreamInspection(
      await loadStreamStore(),
      tabId,
      entry.url,
      inspection,
    );
    persistStreamStore();
    return { ok: true, inspection };
  } catch (err) {
    return { ok: false, error: streamFailure(err) };
  }
}

type SendResult = { ok: true; id: string } | { ok: false; error: StreamFailure };

/** Sends one detected stream to the application. */
async function sendTabStream(
  tabId: number,
  rawUrl: string,
  choice: { variantId?: number; audioId?: number },
): Promise<SendResult> {
  const entry = getTabStreams(await loadStreamStore(), tabId).find((s) => s.url === rawUrl);
  return entry ? await sendStream(tabId, entry, choice) : { ok: false, error: "failed" };
}

/** HLS and DASH go to the stream engine, files as downloads. */
async function sendStream(
  tabId: number,
  entry: DetectedStream,
  choice: { variantId?: number; audioId?: number } = {},
): Promise<SendResult> {
  const parsed = parseHttpUrl(entry.url);
  if (!parsed) return { ok: false, error: "failed" };
  if (!canSendStream(entry)) return { ok: false, error: "refused" };
  try {
    const creds = await streamCredentials(parsed, tabId);
    let id: unknown;
    let filename = entry.label;
    if (isSegmented(entry)) {
      const title = cleanTitle((await browser.tabs.get(tabId).catch(() => undefined))?.title);
      filename = title ?? entry.label;
      const reply = await requestStarting(
        "enqueue_stream",
        enqueueStreamPayload({
          url: parsed.href,
          referrer: entry.referrer,
          headers: creds.headers,
          consent: creds.consent,
          ...choice,
          title,
        }),
        STREAM_REQUEST_TIMEOUT_MS,
      );
      id = reply.id;
    } else {
      const hint = fileNameHint(entry.label);
      const reply = await requestStarting(
        "enqueue",
        {
          source: "stream_sniffer",
          start_paused: false,
          items: [
            {
              url: parsed.href,
              consent: creds.consent,
              ...(creds.headers ? { headers: creds.headers } : {}),
              ...(entry.referrer ? { referrer: entry.referrer } : {}),
              ...(hint ? { filename_hint: hint } : {}),
            },
          ],
        },
        10_000,
      );
      const accepted = Array.isArray(reply.accepted) ? reply.accepted : [];
      id = (accepted[0] as { id?: string } | undefined)?.id;
    }
    if (typeof id !== "string") {
      void updateBadge("error");
      return { ok: false, error: "failed" };
    }
    await appendRecent({ id, filename, state: "Queued", ts: Date.now() });
    void updateBadge("ok");
    return { ok: true, id };
  } catch (err) {
    void updateBadge("error");
    return { ok: false, error: streamFailure(err) };
  }
}

/** Formats a byte count cleanly for the in-page quality dropdown (e.g. `~48 MB`, `1.2 GB`). */
function formatChoiceSize(bytes: number | undefined, approx = true): string | undefined {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0) return undefined;
  const prefix = approx ? "~" : "";
  if (bytes >= 1_000_000_000) return `${prefix}${(bytes / 1_000_000_000).toFixed(1)} GB`;
  if (bytes >= 1_000_000) return `${prefix}${Math.max(1, Math.round(bytes / 1_000_000))} MB`;
  return `${prefix}${Math.max(1, Math.round(bytes / 1_000))} KB`;
}

function qualityBadge(height?: number, label?: string): string | undefined {
  if (height !== undefined) {
    if (height >= 2160) return "4K";
    if (height >= 720) return "HD";
    return undefined;
  }
  if (label && /\b(2160|4k)\b/i.test(label)) return "4K";
  if (label && /\b(1440|1080|720)p\b/i.test(label)) return "HD";
  return undefined;
}

/** Probes available qualities for a page URL (YouTube, Vimeo, etc.) via the daemon's `yt-dlp` sidecar. */
async function probeMediaQualities(tabId: number, pageUrl: URL): Promise<Record<string, unknown>> {
  const tabTitle = cleanTitle((await browser.tabs.get(tabId).catch(() => undefined))?.title);
  try {
    const reply = await requestStarting(
      "inspect_media",
      { url: pageUrl.href },
      STREAM_REQUEST_TIMEOUT_MS,
      undefined,
      startDaemon,
    );
    if (reply.drm === true) {
      return { title: typeof reply.title === "string" ? reply.title : tabTitle, drm: true, choices: [] };
    }
    const rawOpts = Array.isArray(reply.options) ? reply.options : [];
    const choices = rawOpts
      .filter((o): o is Record<string, unknown> => Boolean(o && typeof o === "object"))
      .map((o, idx) => {
        const label = typeof o.label === "string" && o.label ? o.label : "Best quality";
        const audioOnly = o.audio_only === true;
        const ext = typeof o.ext === "string" && o.ext ? o.ext : audioOnly ? "M4A" : "MP4";
        const formatSelector = typeof o.format_selector === "string" ? o.format_selector : undefined;
        const sizeText = formatChoiceSize(
          typeof o.estimated_bytes === "number" ? o.estimated_bytes : undefined,
        );
        const badge = audioOnly ? "AUDIO" : qualityBadge(undefined, label);
        return {
          id: `m:${idx}`,
          label,
          ...(badge ? { badge } : {}),
          format: ext,
          ...(sizeText ? { sizeText } : {}),
          ...(audioOnly ? { audioOnly: true } : {}),
          kind: "media" as const,
          ...(formatSelector ? { formatSelector } : {}),
        };
      });
    return {
      title: typeof reply.title === "string" && reply.title ? reply.title : tabTitle,
      ...(typeof reply.duration_ms === "number" ? { durationMs: reply.duration_ms } : {}),
      choices,
    };
  } catch (err) {
    return {
      title: tabTitle,
      error: STREAM_FAILURE_TEXT[streamFailure(err)],
      choices: [],
    };
  }
}

/** Probes available qualities for the tab's detected streams (HLS/DASH or progressive files). */
async function probeTabStreamQualities(
  tabId: number,
  src: URL | null,
  pageUrl: string | undefined,
  streams: DetectedStream[],
): Promise<Record<string, unknown>> {
  const tabTitle = cleanTitle((await browser.tabs.get(tabId).catch(() => undefined))?.title);
  if (src) {
    const found = classifyStreamResponse({ tabId, url: src.href, documentUrl: pageUrl });
    if (found) addStream(found);
  }
  const videoStreams = streams.filter((s) => s.kind !== "audio" && canSendStream(s));
  const segmented = videoStreams.filter(isSegmented);
  const target = (src ? segmented.find((s) => s.url === src.href) : undefined) ?? segmented[0];

  if (target) {
    const res = await inspectStream(tabId, target.url);
    const inspection = res.inspection as
      | {
          supported: boolean;
          drm: boolean;
          durationMs?: number;
          variants: Array<{ id: number; height?: number; bandwidth?: number; supported: boolean }>;
          audio: Array<{ id: number; default: boolean }>;
        }
      | undefined;
    if (inspection?.drm) return { title: tabTitle, drm: true, choices: [] };
    if (inspection && !inspection.supported) {
      return { title: tabTitle, error: STREAM_FAILURE_TEXT.refused, choices: [] };
    }
    if (inspection) {
      const defaultAudio = inspection.audio.find((a) => a.default) ?? inspection.audio[0];
      const sorted = [...inspection.variants]
        .filter((v) => v.supported)
        .sort((a, b) => (b.height ?? 0) - (a.height ?? 0) || (b.bandwidth ?? 0) - (a.bandwidth ?? 0));
      // Deduplicate by height so the user sees one crisp row per resolution (1080p, 720p, ...).
      const seenHeights = new Set<number>();
      const choices = sorted
        .filter((v) => {
          if (!v.height) return true;
          if (seenHeights.has(v.height)) return false;
          seenHeights.add(v.height);
          return true;
        })
        .slice(0, 10)
        .map((v, idx) => {
          const label = v.height
            ? v.height >= 2160
              ? `4K (${v.height}p)`
              : `${v.height}p`
            : `Quality ${idx + 1}`;
          const estBytes =
            v.bandwidth && inspection.durationMs
              ? Math.round((v.bandwidth / 8) * (inspection.durationMs / 1000))
              : undefined;
          const sizeText = formatChoiceSize(estBytes);
          const badge = qualityBadge(v.height);
          return {
            id: `s:${idx}:${v.id}`,
            label,
            ...(badge ? { badge } : {}),
            format: "MP4",
            ...(sizeText ? { sizeText } : {}),
            kind: "stream" as const,
            streamUrl: target.url,
            variantId: v.id,
            ...(defaultAudio ? { audioId: defaultAudio.id } : {}),
          };
        });
      return {
        title: tabTitle,
        ...(inspection.durationMs !== undefined ? { durationMs: inspection.durationMs } : {}),
        choices,
      };
    }
    // If native HLS/DASH inspection failed (e.g. site requires yt-dlp), fall back to page media probe.
    const page = pageUrl ? parseHttpUrl(pageUrl) : null;
    if (page) return await probeMediaQualities(tabId, page);
    return {
      title: tabTitle,
      error: STREAM_FAILURE_TEXT[(res.error as StreamFailure) ?? "failed"],
      choices: [],
    };
  }

  // Progressive files detected in tab (non-segmented): show clean human-readable rows.
  const choices = videoStreams.slice(0, 8).map((s, idx) => {
    const extMatch = /\.([a-z0-9]{2,5})$/i.exec(s.label);
    const fmt = extMatch ? extMatch[1]!.toUpperCase() : "MP4";
    const sizeText = formatChoiceSize(s.contentLength, false);
    const isUuid = /^[0-9a-f-]{20,}\.[a-z0-9]+$/i.test(s.label);
    return {
      id: `f:${idx}`,
      label: isUuid ? `Video ${idx + 1}` : s.label.slice(0, 32),
      format: fmt,
      ...(sizeText ? { sizeText } : {}),
      kind: "file" as const,
      streamUrl: s.url,
    };
  });
  return { title: tabTitle, choices };
}

/** Sends a page URL (e.g. YouTube, Vimeo) to the daemon's verified `yt-dlp` media runner. */
async function sendMediaPage(
  tabId: number,
  pageUrl: URL,
  opts: {
    formatSelector?: string;
    embedSubtitles?: boolean;
    embedThumbnail?: boolean;
    allowPlaylist?: boolean;
  } = {},
): Promise<SendResult> {
  try {
    const title = cleanTitle((await browser.tabs.get(tabId).catch(() => undefined))?.title);
    const reply = await requestStarting(
      "enqueue_media",
      {
        url: pageUrl.href,
        ...(opts.formatSelector ? { format_selector: opts.formatSelector } : {}),
        ...(opts.embedSubtitles ? { embed_subtitles: true } : {}),
        ...(opts.embedThumbnail ? { embed_thumbnail: true } : {}),
        ...(opts.allowPlaylist ? { allow_playlist: true } : {}),
      },
      STREAM_REQUEST_TIMEOUT_MS,
      undefined,
      startDaemon,
    );
    const id = reply.id;
    if (typeof id !== "string") {
      void updateBadge("error");
      return { ok: false, error: "failed" };
    }
    await appendRecent({
      id,
      filename: title ?? pageUrl.hostname,
      state: "Running",
      ts: Date.now(),
    });
    void updateBadge("ok");
    return { ok: true, id };
  } catch (err) {
    void updateBadge("error");
    return { ok: false, error: streamFailure(err) };
  }
}

/** What the button on a video asks. `pageUrl` is the frame of the video. */
async function answerVideo(
  { type, src, choice }: VideoMessage,
  tab: { id: number },
  pageUrl: string | undefined,
): Promise<Record<string, unknown>> {
  const [settings, { allUrls }, store] = await Promise.all([
    loadSettings(),
    hasOptionalPermissions(),
    loadStreamStore(),
  ]);
  const pageHost = pageUrl ? parseHttpUrl(pageUrl)?.hostname.toLowerCase() : undefined;
  if (type === "video_mute_host") {
    if (!pageHost) return { ok: false };
    const prev = settings.videoButtonMutedHosts ?? [];
    if (!prev.includes(pageHost)) {
      await saveSettings({ ...settings, videoButtonMutedHosts: [...prev, pageHost] });
    }
    return { ok: true };
  }
  const muted = Boolean(pageHost && (settings.videoButtonMutedHosts ?? []).includes(pageHost));
  const tabStreams = getTabStreams(store, tab.id);
  const offer =
    settings.videoButton && allUrls && !muted ? offerVideo(src, tabStreams, pageUrl) : null;
  if (type === "video_offer") return { offer: offer?.kind ?? null };
  if (type === "video_qualities") {
    if (!offer) return { error: STREAM_FAILURE_TEXT.refused, choices: [] };
    if (offer.kind === "media") return await probeMediaQualities(tab.id, offer.url);
    if (offer.kind === "choose") {
      return await probeTabStreamQualities(tab.id, src, pageUrl, tabStreams);
    }
    const sizeText = formatChoiceSize(offer.stream?.contentLength, false);
    return {
      title: cleanTitle((await browser.tabs.get(tab.id).catch(() => undefined))?.title),
      choices: [
        {
          id: "f:0",
          label: "Original video",
          format: "MP4",
          ...(sizeText ? { sizeText } : {}),
          kind: "file",
          streamUrl: offer.url.href,
        },
      ],
    };
  }
  if (!offer) return { ok: false, text: STREAM_FAILURE_TEXT.refused };

  // User picked a specific quality in the in-page dropdown.
  if (choice) {
    const pickedLabel = choice.label ? ` ${choice.label}` : "";
    if (choice.kind === "media") {
      const target = offer.kind === "media" ? offer.url : pageUrl ? parseHttpUrl(pageUrl) : null;
      if (!target) return { ok: false, text: STREAM_FAILURE_TEXT.refused };
      const sent = await sendMediaPage(tab.id, target, {
        ...(choice.formatSelector ? { formatSelector: choice.formatSelector } : {}),
        ...(choice.embedSubtitles ? { embedSubtitles: true } : {}),
        ...(choice.embedThumbnail ? { embedThumbnail: true } : {}),
        ...(choice.allowPlaylist ? { allowPlaylist: true } : {}),
      });
      return {
        ok: sent.ok,
        text: sent.ok ? `Downloading${pickedLabel} in Downdeck` : STREAM_FAILURE_TEXT[sent.error],
      };
    }
    if (choice.kind === "stream" && choice.streamUrl) {
      const sent = await sendTabStream(tab.id, choice.streamUrl.href, {
        ...(choice.variantId !== undefined ? { variantId: choice.variantId } : {}),
        ...(choice.audioId !== undefined ? { audioId: choice.audioId } : {}),
      });
      return {
        ok: sent.ok,
        text: sent.ok ? `Downloading${pickedLabel} in Downdeck` : STREAM_FAILURE_TEXT[sent.error],
      };
    }
    if (choice.kind === "file" && choice.streamUrl) {
      const entry =
        tabStreams.find((s) => s.url === choice.streamUrl!.href) ??
        describeVideo(tab.id, choice.streamUrl, pageUrl);
      const sent = await sendStream(tab.id, entry);
      return {
        ok: sent.ok,
        text: sent.ok ? "Sent to Downdeck" : STREAM_FAILURE_TEXT[sent.error],
      };
    }
  }

  if (offer.kind === "choose") {
    // Fallback when saved without a specific choice (e.g. older caller or fallback button).
    const found = src && classifyStreamResponse({ tabId: tab.id, url: src.href, documentUrl: pageUrl });
    if (found) addStream(found);
    openStreamPicker(tab);
    return {};
  }
  if (offer.kind === "media") {
    const sent = await sendMediaPage(tab.id, offer.url);
    return { ok: sent.ok, text: sent.ok ? "Sent to Downdeck" : STREAM_FAILURE_TEXT[sent.error] };
  }
  const sent = await sendStream(tab.id, offer.stream ?? describeVideo(tab.id, offer.url, pageUrl));
  return { ok: sent.ok, text: sent.ok ? "Sent to Downdeck" : STREAM_FAILURE_TEXT[sent.error] };
}

async function loadArmedRefresh(): Promise<ArmedRefreshState | null> {
  try {
    const res = await browser.storage.session.get(ARMED_REFRESH_KEY);
    const raw = res[ARMED_REFRESH_KEY] as ArmedRefreshState | undefined;
    return isArmedRefreshActive(raw) ? raw : null;
  } catch {
    return null;
  }
}

async function readHeadersHelper(
  effUrl: string,
  host: string,
  dlItem: DownloadLike,
  tabId: number,
  settings: ExtensionSettings,
  forceConsent = false,
) {
  return readConsentedHeaders(
    effUrl,
    host,
    dlItem,
    tabId,
    settings,
    {
      hasCookiesPermission: async (url) =>
        browser.permissions.contains({ permissions: ["cookies"], origins: [url] }),
      getAllCookies: async (details) => {
        const out = await browser.cookies.getAll(details);
        return out.map((c) => ({ name: c.name, value: c.value }));
      },
      getAllCookieStores: async () => {
        const stores = await browser.cookies.getAllCookieStores();
        return stores.map((s) => ({ id: s.id, tabIds: s.tabIds }));
      },
      getTabCookieStoreId: async (tid) => {
        try {
          const tabsApi = browser.tabs as
            | { get?: (id: number) => Promise<{ cookieStoreId?: string }> }
            | undefined;
          const tab = await tabsApi?.get?.(tid);
          return tab?.cookieStoreId;
        } catch {
          return undefined;
        }
      },
    },
    forceConsent,
  );
}

async function registerContextMenus(): Promise<void> {
  try {
    await browser.contextMenus.removeAll();
    browser.contextMenus.create({
      id: MENU_DOWNLOAD,
      title: "Download with Downdeck",
      contexts: ["link", "video", "audio", "image"],
    });
    browser.contextMenus.create({
      id: MENU_DOWNLOAD_CREDS,
      title: "Download with Downdeck — including login cookies",
      contexts: ["link"],
    });
    browser.contextMenus.create({
      id: MENU_CAPTURE_PAGE,
      title: "Capture all links on this page…",
      contexts: ["page"],
    });
    browser.contextMenus.create({
      id: MENU_CAPTURE_SEL,
      title: "Capture selected links…",
      contexts: ["selection"],
    });
    browser.contextMenus.create({
      id: MENU_REFRESH,
      title: "Refresh expired download…",
      contexts: ["action"],
    });
  } catch {
    // Context menus may be unavailable in stripped test environments.
  }
}

async function captureTabToLinkGrabber(tabId: number, mode: "page" | "selection"): Promise<boolean> {
  try {
    const results = await browser.scripting.executeScript({
      target: { tabId },
      func: collectLinksFromDocument,
      args: [mode],
    });
    const payload = results[0]?.result;
    if (!payload) return false;
    let sourceCookieStoreId: string | undefined;
    try {
      const tabsApi = browser.tabs as
        | { get?: (id: number) => Promise<{ cookieStoreId?: string; incognito?: boolean }> }
        | undefined;
      const tab = await tabsApi?.get?.(tabId);
      if (tab?.incognito) return false;
      sourceCookieStoreId = tab?.cookieStoreId;
    } catch {
      // Best-effort tab cookie store lookup.
    }
    const enriched: typeof payload = {
      ...payload,
      sourceTabId: tabId,
      ...(sourceCookieStoreId ? { sourceCookieStoreId } : {}),
    };
    const key = makeSessionCaptureKey();
    await browser.storage.session.set({ [key]: enriched });
    await browser.tabs.create({ url: browser.runtime.getURL(`/linkgrabber.html#${key}`) });
    return true;
  } catch {
    return false;
  }
}

async function enqueueContextMenuUrl(
  rawUrl: string,
  referrer: string | undefined,
  tabId: number,
  forceCreds: boolean,
): Promise<void> {
  const parsed = parseHttpUrl(rawUrl);
  if (!parsed) {
    void updateBadge("error");
    return;
  }
  const host = parsed.hostname.toLowerCase();
  const settings = await loadSettings();
  const creds = await readHeadersHelper(
    parsed.href,
    host,
    { id: -1, url: parsed.href },
    tabId,
    settings,
    forceCreds,
  );
  const item: Record<string, unknown> = {
    url: parsed.href,
    consent: creds.consent,
  };
  const safeRef = validateRefreshReferrer(referrer);
  if (safeRef) item.referrer = safeRef;
  if (creds.headers && Object.keys(creds.headers).length > 0) {
    item.headers = creds.headers;
  }
  try {
    const reply = await requestStarting(
      "enqueue",
      { source: "context_menu", items: [item] },
      3_000,
      undefined,
      startDaemon,
    );
    const accepted = Array.isArray(reply.accepted) ? reply.accepted : [];
    if (accepted.length > 0) {
      const first = accepted[0] as { id?: string; state?: string };
      if (first.id) {
        await appendRecent({
          id: first.id,
          filename: parsed.pathname.split("/").pop() || host,
          state: first.state ?? "Running",
          ts: Date.now(),
        });
      }
      void updateBadge("ok");
    } else {
      void updateBadge("error");
    }
  } catch {
    void updateBadge("error");
  }
}

/** `letGo` lets the browser go on with a download that it holds back until this extension has decided. */
async function handleDownload(rawItem: DownloadLike, letGo: () => void): Promise<void> {
  if (nativeClient.hasVersionMismatch()) return;
  let current: DownloadLike;
  try {
    const found = await browser.downloads.search({ id: rawItem.id });
    if (found.length === 0) return;
    current = found[0] as unknown as DownloadLike;
    // While the browser holds a download, only the event has the name of the file.
    if (!current.filename) current = { ...current, filename: rawItem.filename };
  } catch {
    return;
  }

  // Smart Refresh intercept: if user armed an expired download within the last 5 minutes
  // and this download matches by filename, route to `refresh` instead of a new enqueue.
  const armed = await loadArmedRefresh();
  if (armed && matchesArmedDownload(armed, current)) {
    const [settings] = await Promise.all([loadSettings(), methodCacheReady]);
    const entry = memoryMethodCache.entries[current.url];
    const tabId = entry?.tabId ?? -1;
    inFlightHandoffs += 1;
    try {
      const rr = await executeSmartRefresh(armed, current, {
        request: (op, payload, timeoutMs) => nativeClient.request(op, payload, timeoutMs),
        cancelBrowserDownload: (id) => browser.downloads.cancel(id),
        eraseBrowserDownload: async (id) => {
          await browser.downloads.erase({ id });
        },
        readHeaders: (effUrl, host, dlItem, withCreds) =>
          readHeadersHelper(effUrl, host, dlItem, tabId, settings, withCreds),
        onBadge: (kind) => void updateBadge(kind),
      });
      if (rr.outcome === "refreshed") {
        await browser.storage.session.remove(ARMED_REFRESH_KEY).catch(() => {});
      }
      await appendLog({
        ts: Date.now(),
        outcome: rr.outcome === "refreshed" ? "committed" : "fail_open",
        reason: rr.message,
      });
    } finally {
      inFlightHandoffs = Math.max(0, inFlightHandoffs - 1);
    }
    return;
  }

  const [settings, bypassNextUntil] = await Promise.all([
    loadSettings(),
    loadBypassNextUntil(),
    methodCacheReady,
  ]);
  const cache = memoryMethodCache;

  const verdict = classify({
    item: current,
    cache,
    settings,
    bypassNextUntil,
    inFlightCount: inFlightHandoffs,
  });
  if (!verdict.intercept) return;

  inFlightHandoffs += 1;
  try {
    const entry = cache.entries[verdict.effectiveUrl] ?? cache.entries[current.url];
    const tabId = entry?.tabId ?? -1;
    const res = await executeHandoff(current, verdict.host, {
      request: (op, payload, timeoutMs, onLate) =>
        op === "enqueue"
          ? requestStarting(op, payload, timeoutMs, onLate)
          : nativeClient.request(op, payload, timeoutMs),
      pauseKeepsConnection: import.meta.env.BROWSER !== "firefox",
      needsMatch: verdict.needsMatch,
      pauseBrowserDownload: async (id) => {
        await notePaused(id, true);
        await browser.downloads.pause(id);
      },
      resumeBrowserDownload: async (id) => {
        letGo();
        await browser.downloads.resume(id);
        await notePaused(id, false);
      },
      cancelBrowserDownload: async (id) => {
        await browser.downloads.cancel(id);
        await notePaused(id, false);
      },
      eraseBrowserDownload: async (id) => {
        await browser.downloads.erase({ id });
      },
      readHeaders: (effUrl, host, dlItem) =>
        readHeadersHelper(effUrl, host, dlItem, tabId, settings, false),
      onBadge: (kind) => void updateBadge(kind),
    });

    await appendLog({
      ts: Date.now(),
      outcome: res.outcome,
      reason: res.reason,
      duplicatePossible: res.duplicatePossible,
      authPromptHost: res.authPromptHost,
    });
    if (res.outcome === "committed" && res.daemonId) {
      await appendRecent({
        id: res.daemonId,
        filename: res.filename ?? verdict.host,
        state: "Running",
        ts: Date.now(),
      });
    }
  } finally {
    inFlightHandoffs = Math.max(0, inFlightHandoffs - 1);
  }
}

function isTrustedSender(sender: { id?: string; url?: string }): boolean {
  if (sender.id !== browser.runtime.id) return false;
  if (!sender.url) return false;
  const ownOrigin = browser.runtime.getURL("");
  return sender.url.startsWith(ownOrigin);
}

export default defineBackground(() => {
  void reloadIfOutdated().catch(() => {});
  streamStoreReady = loadStreamStore();
  methodCacheReady = loadMethodCache();
  resumeLeftBehind();
  listenToRequests();
  void loadSettings().then((s) => syncAlarm(s.alarmPeriodSecs));

  browser.tabs?.onRemoved?.addListener((tabId) => {
    void forgetTabStreams(tabId);
  });
  browser.tabs?.onActivated?.addListener(() => void renderBadge());
  browser.windows?.onFocusChanged?.addListener(() => void renderBadge());
  browser.tabs?.onUpdated?.addListener((tabId, changeInfo) => {
    if (changeInfo.url) void forgetTabStreams(tabId);
  });

  browser.runtime.onInstalled.addListener(({ reason }) => {
    void loadSettings().then((s) => saveSettings(s));
    void registerContextMenus();
    void updateBadge();
    // The browser forgets registered scripts when the extension gets a new version.
    void syncVideoButton();
    if (reason === "install") {
      void startWithBrowser();
      void browser.tabs.create({ url: browser.runtime.getURL("/welcome.html") }).catch(() => {});
    }
  });

  browser.runtime.onStartup.addListener(() => void startWithBrowser());

  browser.contextMenus?.onClicked.addListener((info, tab) => {
    const tabId = tab?.id ?? -1;
    if (info.menuItemId === MENU_DOWNLOAD) {
      const target = info.linkUrl ?? info.srcUrl;
      if (target) void enqueueContextMenuUrl(target, info.pageUrl, tabId, false);
    } else if (info.menuItemId === MENU_DOWNLOAD_CREDS) {
      if (info.linkUrl) void enqueueContextMenuUrl(info.linkUrl, info.pageUrl, tabId, true);
    } else if (info.menuItemId === MENU_CAPTURE_PAGE && tabId >= 0) {
      void captureTabToLinkGrabber(tabId, "page");
    } else if (info.menuItemId === MENU_CAPTURE_SEL && tabId >= 0) {
      void captureTabToLinkGrabber(tabId, "selection");
    } else if (info.menuItemId === MENU_REFRESH) {
      void browser.action.openPopup?.().catch(() => {});
    }
  });

  browser.permissions.onAdded.addListener(() => {
    listenToRequests();
    void syncVideoButton();
  });

  // Without the permission nothing is detected, so what was found before goes as well.
  browser.permissions.onRemoved.addListener(() => {
    void syncVideoButton();
    void browser.permissions
      .contains({ origins: ["<all_urls>"] })
      .then((granted) => {
        if (granted) return;
        memoryStreamStore = emptyStreamStore();
        persistStreamStore();
        return renderBadge();
      })
      .catch(() => {});
  });

  if (import.meta.env.BROWSER === "firefox") {
    browser.downloads.onCreated.addListener((item) => {
      void handleDownload(item as unknown as DownloadLike, () => {});
    });
  } else {
    // The browser asks for the name before it shows a download, and waits for the answer (Chromium: 15 s).
    // So a download that Downdeck takes never appears in the browser.
    browser.downloads.onDeterminingFilename.addListener((item, suggest) => {
      let held = true;
      const letGo = () => {
        if (held) suggest();
        held = false;
      };
      void handleDownload(item as unknown as DownloadLike, letGo)
        .catch(() => {})
        .finally(letGo);
      return true;
    });
  }

  browser.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name !== ALARM_NAME) return;
    // Never disconnect mid-handoff or while a popup is subscribed to live events.
    if (inFlightHandoffs > 0 || openPopupPorts.size > 0) return;
    void probeHostStatus(false).finally(() => {
      if (inFlightHandoffs === 0 && openPopupPorts.size === 0) {
        nativeClient.disconnect();
      }
    });
  });

  browser.runtime.onConnect.addListener((port) => {
    if (port.name !== "popup" || !isTrustedSender(port.sender ?? {})) {
      port.disconnect();
      return;
    }
    openPopupPorts.add(port);
    port.onDisconnect.addListener(() => {
      openPopupPorts.delete(port);
      if (openPopupPorts.size === 0 && inFlightHandoffs === 0) {
        void nativeClient.request("unsubscribe", {}, 1_500).catch(() => {});
      }
    });
  });

  browser.commands.onCommand.addListener((command, tab) => {
    if (command === OPEN_PICKER_COMMAND) {
      openStreamPicker(tab);
    } else if (command === "toggle-capture") {
      void loadSettings().then((s) =>
        saveSettings({ ...s, captureEnabled: !s.captureEnabled }).then(() => updateBadge()),
      );
    } else if (command === "bypass-next") {
      void browser.storage.session
        .set({ [BYPASS_NEXT_KEY]: Date.now() + ONE_SHOT_BYPASS_MS })
        .catch(() => {});
    }
  });

  // The button on videos. Its script runs in pages, so it can ask for this and for nothing else.
  browser.runtime.onMessage.addListener((msg: unknown, sender, sendResponse) => {
    const tabId = sender.tab?.id;
    if (sender.id !== browser.runtime.id || tabId === undefined || isTrustedSender(sender)) return false;
    const video = readVideoMessage(msg);
    if (!video) return false;
    void answerVideo(video, { id: tabId }, sender.url ?? sender.tab?.url).then(sendResponse, () => sendResponse({}));
    return true;
  });

  browser.runtime.onMessage.addListener((msg: unknown, sender, sendResponse) => {
    if (!isTrustedSender(sender)) return false;
    if (!msg || typeof msg !== "object") return false;
    const req = msg as Record<string, unknown>;
    const type = req.type;

    const handle = async (): Promise<unknown> => {
      switch (type) {
        case "get_snapshot": {
          await probeHostStatus(true);
          return await buildSnapshot();
        }
        case "save_settings": {
          const next = await saveSettings(req.settings as ExtensionSettings);
          await Promise.all([updateBadge(), syncVideoButton()]);
          return next;
        }
        case "toggle_capture": {
          const s = await loadSettings();
          const next = await saveSettings({ ...s, captureEnabled: Boolean(req.enabled) });
          await updateBadge();
          return next;
        }
        case "toggle_video_button": {
          const s = await loadSettings();
          const next = await saveSettings({ ...s, videoButton: Boolean(req.enabled) });
          await syncVideoButton();
          return next;
        }
        case "unmute_video_host": {
          const host = typeof req.host === "string" ? normalizeHost(req.host) : null;
          if (!host) return await loadSettings();
          const s = await loadSettings();
          const videoButtonMutedHosts = (s.videoButtonMutedHosts ?? []).filter((h) => h !== host);
          return await saveSettings({ ...s, videoButtonMutedHosts });
        }
        case "toggle_site_bypass": {
          const host = typeof req.host === "string" ? normalizeHost(req.host) : null;
          if (!host) return await loadSettings();
          const s = await loadSettings();
          const exists = s.bypassHosts.some((r) => r.host === host && !r.includeSubdomains);
          const bypassHosts = exists
            ? s.bypassHosts.filter((r) => !(r.host === host && !r.includeSubdomains))
            : [...s.bypassHosts, { host, includeSubdomains: false }];
          return await saveSettings({ ...s, bypassHosts });
        }
        case "trust_host": {
          const host = typeof req.host === "string" ? normalizeHost(req.host) : null;
          if (!host) return await loadSettings();
          const s = await loadSettings();
          const trustedHosts = s.trustedHosts.some((r) => r.host === host)
            ? s.trustedHosts
            : [...s.trustedHosts, { host, includeSubdomains: Boolean(req.includeSubdomains) }];
          await browser.storage.session.remove(PENDING_TRUST_KEY).catch(() => {});
          return await saveSettings({ ...s, trustedHosts });
        }
        case "dismiss_trust_prompt": {
          await browser.storage.session.remove(PENDING_TRUST_KEY).catch(() => {});
          return true;
        }
        case "arm_bypass_next": {
          const until = Date.now() + ONE_SHOT_BYPASS_MS;
          await browser.storage.session.set({ [BYPASS_NEXT_KEY]: until });
          return until;
        }
        case "pause_all": {
          await nativeClient.request("pause_all", {}, 3_000);
          await probeHostStatus(false);
          return await buildSnapshot();
        }
        case "resume_all": {
          await nativeClient.request("resume_all", {}, 3_000);
          await probeHostStatus(false);
          return await buildSnapshot();
        }
        case "start_daemon": {
          nativeClient.resetVersionMismatch();
          await nativeClient.request("start_daemon", {}, 5_000);
          await probeHostStatus(true);
          return await buildSnapshot();
        }
        case "capture_active_tab": {
          const mode = req.mode === "selection" ? "selection" : "page";
          const tabId = typeof req.tabId === "number" ? req.tabId : -1;
          if (tabId < 0) return { ok: false };
          const ok = await captureTabToLinkGrabber(tabId, mode);
          return { ok };
        }
        case "linkgrabber_send": {
          const rawItems = Array.isArray(req.items) ? (req.items as GrabberItem[]) : [];
          const settings = await loadSettings();
          const withCreds = Boolean(req.withCreds);
          const sourceTabId =
            typeof req.sourceTabId === "number" && req.sourceTabId >= 0 ? req.sourceTabId : -1;
          const sourceCookieStoreId =
            typeof req.sourceCookieStoreId === "string" && req.sourceCookieStoreId.length > 0
              ? req.sourceCookieStoreId
              : undefined;
          return await sendLinkGrabberBatches(
            rawItems,
            {
              startPaused: Boolean(req.startPaused),
              includeCookies: withCreds,
            },
            {
              request: (op, payload, timeoutMs) =>
                requestStarting(op, payload, timeoutMs, undefined, startDaemon),
              readCookiesForUrl: async (url, host) => {
                const creds = await readHeadersHelper(
                  url,
                  host,
                  {
                    id: -1,
                    url,
                    ...(sourceCookieStoreId ? { cookieStoreId: sourceCookieStoreId } : {}),
                  },
                  sourceTabId,
                  settings,
                  true,
                );
                return creds.headers?.Cookie;
              },
            },
          );
        }
        case "arm_refresh": {
          const id = typeof req.id === "string" ? req.id : "";
          const filename = typeof req.filename === "string" ? req.filename : "";
          const host = typeof req.host === "string" ? req.host : "";
          const referrer = typeof req.referrer === "string" ? req.referrer : undefined;
          const withCreds = Boolean(req.withCreds);
          if (!id || !filename) return { ok: false, error: "invalid_item" };
          const armed = armRefreshState({ id, filename, host, referrer }, withCreds);
          await browser.storage.session.set({ [ARMED_REFRESH_KEY]: armed });
          let openedTab = false;
          let referrerError: string | undefined;
          if (referrer) {
            const safeRef = validateRefreshReferrer(referrer);
            if (safeRef) {
              await browser.tabs.create({ url: safeRef }).catch(() => {});
              openedTab = true;
            } else {
              referrerError = "Blocked unsafe referrer URL (only http/https allowed).";
            }
          }
          return { ok: true, armed, openedTab, referrerError };
        }
        case "disarm_refresh": {
          await browser.storage.session.remove(ARMED_REFRESH_KEY).catch(() => {});
          return { ok: true };
        }
        case "get_recent_browser_downloads": {
          const found = await browser.downloads
            .search({ limit: 5, orderBy: ["-startTime"] })
            .catch(() => []);
          return found.map((d) => ({
            id: d.id,
            url: d.url,
            filename: d.filename,
            state: d.state,
          }));
        }
        case "pick_refresh_download": {
          const armed = await loadArmedRefresh();
          const dlId = typeof req.downloadId === "number" ? req.downloadId : -1;
          if (!armed || dlId < 0) {
            return {
              outcome: "failed",
              message: "The time for the new link is over. Choose Refresh link again.",
              browserCopyKept: true,
            };
          }
          const found = await browser.downloads.search({ id: dlId }).catch(() => []);
          if (found.length === 0) {
            return {
              outcome: "failed",
              message: "The browser no longer has this download.",
              browserCopyKept: false,
            };
          }
          const item = found[0] as unknown as DownloadLike;
          const settings = await loadSettings();
          const rr = await executeSmartRefresh(armed, item, {
            request: (op, payload, timeoutMs) => nativeClient.request(op, payload, timeoutMs),
            cancelBrowserDownload: (id) => browser.downloads.cancel(id),
            eraseBrowserDownload: async (id) => {
              await browser.downloads.erase({ id });
            },
            readHeaders: (effUrl, host, dlItem, withCreds) =>
              readHeadersHelper(effUrl, host, dlItem, -1, settings, withCreds),
            onBadge: (kind) => void updateBadge(kind),
          });
          if (rr.outcome === "refreshed") {
            await browser.storage.session.remove(ARMED_REFRESH_KEY).catch(() => {});
          }
          return rr;
        }
        case "get_tab_streams": {
          const tabId = typeof req.tabId === "number" ? req.tabId : -1;
          if (tabId < 0) return [];
          const store = await loadStreamStore();
          return getTabStreams(store, tabId);
        }
        case "inspect_stream": {
          const tabId = typeof req.tabId === "number" ? req.tabId : -1;
          return await inspectStream(tabId, typeof req.url === "string" ? req.url : "");
        }
        case "send_stream": {
          const tabId = typeof req.tabId === "number" ? req.tabId : -1;
          return await sendTabStream(tabId, typeof req.url === "string" ? req.url : "", {
            variantId: choiceId(req.variantId),
            audioId: choiceId(req.audioId),
          });
        }
        default:
          return { error: "unknown_message" };
      }
    };

    // Without an answer, the page that asked would wait until the browser stops this worker.
    void handle().then(sendResponse, () => sendResponse(NOT_DONE));
    return true;
  });
});
