import { defineBackground } from "wxt/utils/define-background";
import { browser } from "wxt/browser";
import { classify } from "../src/lib/classify";
import { readConsentedHeaders } from "../src/lib/credentials";
import { executeHandoff } from "../src/lib/handoff";
import {
  emptyMethodCache,
  METHOD_CACHE_KEY,
  recordBeforeRedirect,
  recordBeforeRequest,
} from "../src/lib/methodCache";
import { NativeClientError, NativePortClient, type NativeEventMessage } from "../src/lib/nativePort";
import {
  BYPASS_NEXT_KEY,
  defaultSettings,
  normalizeHost,
  ONE_SHOT_BYPASS_MS,
  sanitizeSettings,
  SETTINGS_STORAGE_KEY,
} from "../src/lib/settings";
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

const ALARM_NAME = "ezdl_status_tick";
const MAX_LOG_ENTRIES = 50;
const MAX_RECENT_ITEMS = 5;
const HANDOFF_LOG_KEY = "ezdl_handoff_log_v1";
const RECENT_KEY = "ezdl_recent_v1";
const PENDING_TRUST_KEY = "ezdl_pending_trust_host";

let inFlightHandoffs = 0;
const openPopupPorts = new Set<{ postMessage(msg: unknown): void; disconnect(): void }>();
let badgeResetTimer: ReturnType<typeof setTimeout> | null = null;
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
let webRequestRegistered = false;
let cacheWriteChain: Promise<void> = Promise.resolve();
let memoryMethodCache: MethodCacheState = emptyMethodCache();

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

async function loadMethodCache(): Promise<MethodCacheState> {
  try {
    const res = await browser.storage.session.get(METHOD_CACHE_KEY);
    const raw = res[METHOD_CACHE_KEY] as MethodCacheState | undefined;
    if (raw && typeof raw === "object" && raw.entries && Array.isArray(raw.order)) {
      memoryMethodCache = raw;
      return raw;
    }
  } catch {
    // Use in-memory cache if storage.session unavailable.
  }
  return memoryMethodCache;
}

function persistMethodCache(): void {
  const snapshot = memoryMethodCache;
  cacheWriteChain = cacheWriteChain
    .then(() => browser.storage.session.set({ [METHOD_CACHE_KEY]: snapshot }))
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

async function hasOptionalPermissions(): Promise<{ webRequest: boolean; allUrls: boolean; cookies: boolean }> {
  try {
    const [wr, urls, ck] = await Promise.all([
      browser.permissions.contains({ permissions: ["webRequest"] }),
      browser.permissions.contains({ origins: ["<all_urls>"] }),
      browser.permissions.contains({ permissions: ["cookies"] }),
    ]);
    return { webRequest: wr, allUrls: urls, cookies: ck };
  } catch {
    return { webRequest: false, allUrls: false, cookies: false };
  }
}

async function updateBadge(override?: "ok" | "error"): Promise<void> {
  if (badgeResetTimer !== null) {
    clearTimeout(badgeResetTimer);
    badgeResetTimer = null;
  }
  const settings = await loadSettings();
  if (override === "ok") {
    await browser.action.setBadgeText({ text: "✓" }).catch(() => {});
    await browser.action.setBadgeBackgroundColor({ color: "#176b30" }).catch(() => {});
    badgeResetTimer = setTimeout(() => {
      badgeResetTimer = null;
      void updateBadge();
    }, 3_000);
    return;
  }
  if (
    override === "error" ||
    cachedConnection === "host_missing" ||
    cachedConnection === "daemon_offline" ||
    cachedConnection === "update_required"
  ) {
    await browser.action.setBadgeText({ text: "!" }).catch(() => {});
    await browser.action.setBadgeBackgroundColor({ color: "#b42318" }).catch(() => {});
    return;
  }
  if (!settings.captureEnabled) {
    await browser.action.setBadgeText({ text: "OFF" }).catch(() => {});
    await browser.action.setBadgeBackgroundColor({ color: "#4a5260" }).catch(() => {});
    return;
  }
  if (cachedStatus.awaitingRefresh > 0) {
    await browser.action.setBadgeText({ text: String(cachedStatus.awaitingRefresh) }).catch(() => {});
    await browser.action.setBadgeBackgroundColor({ color: "#7a5000" }).catch(() => {});
    return;
  }
  await browser.action.setBadgeText({ text: "" }).catch(() => {});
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

function registerWebRequestListeners(): void {
  if (webRequestRegistered || !browser.webRequest) return;
  webRequestRegistered = true;
  const filter: Parameters<typeof browser.webRequest.onBeforeRequest.addListener>[1] = {
    urls: ["<all_urls>"],
    types: ["main_frame", "sub_frame", "other"],
  };
  browser.webRequest.onBeforeRequest.addListener((details) => {
    memoryMethodCache = recordBeforeRequest(memoryMethodCache, {
      url: details.url,
      method: details.method,
      tabId: details.tabId,
      requestId: details.requestId,
    });
    persistMethodCache();
  }, filter);
  browser.webRequest.onBeforeRedirect.addListener((details) => {
    memoryMethodCache = recordBeforeRedirect(memoryMethodCache, {
      url: details.url,
      redirectUrl: details.redirectUrl,
      method: details.method,
      tabId: details.tabId,
      requestId: details.requestId,
    });
    persistMethodCache();
  }, filter);
}

async function ensureOptionalListeners(): Promise<void> {
  const perms = await hasOptionalPermissions();
  if (perms.webRequest && perms.allUrls) {
    registerWebRequestListeners();
  }
}

async function handleDownloadCreated(rawItem: DownloadLike): Promise<void> {
  if (nativeClient.hasVersionMismatch()) return;
  let current: DownloadLike;
  try {
    const found = await browser.downloads.search({ id: rawItem.id });
    if (found.length === 0) return;
    current = found[0] as unknown as DownloadLike;
  } catch {
    return;
  }

  const [settings, perms, bypassNextUntil, cache] = await Promise.all([
    loadSettings(),
    hasOptionalPermissions(),
    loadBypassNextUntil(),
    loadMethodCache(),
  ]);

  const verdict = classify({
    item: current,
    cache,
    settings,
    permissionsGranted: perms.webRequest && perms.allUrls,
    bypassNextUntil,
    inFlightCount: inFlightHandoffs,
  });
  if (!verdict.intercept) return;

  inFlightHandoffs += 1;
  try {
    const entry = cache.entries[verdict.effectiveUrl] ?? cache.entries[current.url];
    const tabId = entry?.tabId ?? -1;
    const res = await executeHandoff(current, verdict.host, {
      request: (op, payload, timeoutMs) => nativeClient.request(op, payload, timeoutMs),
      pauseBrowserDownload: (id) => browser.downloads.pause(id),
      resumeBrowserDownload: (id) => browser.downloads.resume(id),
      cancelBrowserDownload: (id) => browser.downloads.cancel(id),
      eraseBrowserDownload: async (id) => {
        await browser.downloads.erase({ id });
      },
      readHeaders: (effUrl, host, dlItem) =>
        readConsentedHeaders(effUrl, host, dlItem, tabId, settings, {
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
        }),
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
  void ensureOptionalListeners();
  void loadMethodCache();
  void loadSettings().then((s) => syncAlarm(s.alarmPeriodSecs));

  browser.runtime.onInstalled.addListener(() => {
    void loadSettings().then((s) => saveSettings(s));
    void updateBadge();
  });

  browser.permissions.onAdded.addListener(() => {
    void ensureOptionalListeners();
  });

  browser.downloads.onCreated.addListener((item) => {
    void handleDownloadCreated(item as unknown as DownloadLike);
  });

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

  browser.commands.onCommand.addListener((command) => {
    if (command === "toggle-capture") {
      void loadSettings().then((s) =>
        saveSettings({ ...s, captureEnabled: !s.captureEnabled }).then(() => updateBadge()),
      );
    } else if (command === "bypass-next") {
      void browser.storage.session
        .set({ [BYPASS_NEXT_KEY]: Date.now() + ONE_SHOT_BYPASS_MS })
        .catch(() => {});
    }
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
          await updateBadge();
          return next;
        }
        case "toggle_capture": {
          const s = await loadSettings();
          const next = await saveSettings({ ...s, captureEnabled: Boolean(req.enabled) });
          await ensureOptionalListeners();
          await updateBadge();
          return next;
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
          await browser.storage.session.set({ [BYPASS_NEXT_KEY]: until }).catch(() => {});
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
        default:
          return { error: "unknown_message" };
      }
    };

    void handle().then(sendResponse);
    return true;
  });
});
