import type { DownloadLike, MethodCacheEntry, MethodCacheState } from "./types";

export const METHOD_CACHE_KEY = "downdeck_method_cache_v1";
export const METHOD_CACHE_TTL_MS = 120_000;
export const METHOD_CACHE_MAX_ENTRIES = 256;

export function emptyMethodCache(): MethodCacheState {
  return {
    entries: {},
    requestTaint: {},
    requestTab: {},
    order: [],
  };
}

function prune(state: MethodCacheState, nowMs: number): MethodCacheState {
  const cutoff = nowMs - METHOD_CACHE_TTL_MS;
  const entries: Record<string, MethodCacheEntry> = {};
  const liveOrder: string[] = [];
  for (const url of state.order) {
    const e = state.entries[url];
    if (!e || e.ts < cutoff) continue;
    entries[url] = e;
    liveOrder.push(url);
  }
  while (liveOrder.length > METHOD_CACHE_MAX_ENTRIES) {
    const evicted = liveOrder.shift();
    if (evicted !== undefined) delete entries[evicted];
  }
  // Keep taint/tab maps bounded to live requestIds referenced by entries.
  const liveIds = new Set(Object.values(entries).map((e) => e.requestId));
  const requestTaint: Record<string, boolean> = {};
  const requestTab: Record<string, number> = {};
  for (const id of liveIds) {
    if (state.requestTaint[id]) requestTaint[id] = true;
    if (typeof state.requestTab[id] === "number") requestTab[id] = state.requestTab[id];
  }
  return { entries, requestTaint, requestTab, order: liveOrder };
}

function touchOrder(order: string[], url: string): string[] {
  const filtered = order.filter((u) => u !== url);
  filtered.push(url);
  return filtered;
}

/** Records a non-blocking webRequest.onBeforeRequest event (method & tab ONLY, zero headers/bodies). */
export function recordBeforeRequest(
  state: MethodCacheState,
  details: { url: string; method: string; tabId: number; requestId: string },
  nowMs = Date.now(),
): MethodCacheState {
  const method = details.method.toUpperCase();
  const tainted = Boolean(state.requestTaint[details.requestId]) || method !== "GET";
  const entries = { ...state.entries };
  const requestTaint = { ...state.requestTaint };
  const requestTab = { ...state.requestTab };
  if (tainted) requestTaint[details.requestId] = true;
  if (details.tabId >= 0) requestTab[details.requestId] = details.tabId;
  entries[details.url] = {
    url: details.url,
    method,
    tabId: details.tabId,
    requestId: details.requestId,
    ts: nowMs,
    tainted,
  };
  return prune(
    {
      entries,
      requestTaint,
      requestTab,
      order: touchOrder(state.order, details.url),
    },
    nowMs,
  );
}

/** Propagates non-GET taint across redirect chains (`onBeforeRedirect`). */
export function recordBeforeRedirect(
  state: MethodCacheState,
  details: { url: string; redirectUrl: string; method: string; tabId: number; requestId: string },
  nowMs = Date.now(),
): MethodCacheState {
  const method = details.method.toUpperCase();
  const prevEntry = state.entries[details.url];
  const tainted =
    Boolean(state.requestTaint[details.requestId]) ||
    Boolean(prevEntry?.tainted) ||
    method !== "GET";
  const entries = { ...state.entries };
  const requestTaint = { ...state.requestTaint };
  const requestTab = { ...state.requestTab };
  if (tainted) requestTaint[details.requestId] = true;
  const tabId = details.tabId >= 0 ? details.tabId : (prevEntry?.tabId ?? -1);
  if (tabId >= 0) requestTab[details.requestId] = tabId;
  entries[details.redirectUrl] = {
    url: details.redirectUrl,
    method,
    tabId,
    requestId: details.requestId,
    ts: nowMs,
    tainted,
  };
  return prune(
    {
      entries,
      requestTaint,
      requestTab,
      order: touchOrder(state.order, details.redirectUrl),
    },
    nowMs,
  );
}

/**
 * How the browser asked for this download, as far as the cache shows it:
 * - `get`: every known hop was a recent `GET`.
 * - `not_get`: a hop was something else. Its age does not matter: a server can take minutes for an export.
 * - `none`: nothing is known, for example because the extension may not see the requests.
 */
export function getEvidence(
  state: MethodCacheState,
  item: DownloadLike,
  nowMs = Date.now(),
): "get" | "not_get" | "none" {
  const cutoff = nowMs - METHOD_CACHE_TTL_MS;
  const eff = item.finalUrl && item.finalUrl.length > 0 ? item.finalUrl : item.url;
  const hops = [...new Set([eff, item.url])]
    .map((url) => state.entries[url])
    .filter((hop) => hop !== undefined);
  if (hops.some((hop) => hop.tainted || hop.method !== "GET" || state.requestTaint[hop.requestId])) {
    return "not_get";
  }
  return state.entries[eff] && hops.every((hop) => hop.ts >= cutoff) ? "get" : "none";
}
