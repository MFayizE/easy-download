import { parseHttpUrl } from "./classify";

/** Non-secret session storage key for tab-scoped detected streams (`<= 20`/tab, `<= 100` global). */
export const STREAM_CACHE_KEY = "downdeck_streams_v1";
export const MAX_STREAMS_PER_TAB = 20;
export const MAX_STREAMS_GLOBAL = 100;
/** Minimum progressive video/audio size before surfacing in the stream sniffer (`512 KiB`). */
export const MIN_PROGRESSIVE_MEDIA_BYTES = 512 * 1024;

export type StreamKind = "hls" | "dash" | "video" | "audio";

export interface StreamVariantInfo {
  id: number;
  width?: number;
  height?: number;
  bandwidth?: number;
  codecs?: string;
  supported: boolean;
}

export interface StreamAudioInfo {
  id: number;
  name: string;
  language?: string;
  default: boolean;
}

/** What the daemon's own stream engine says about a stream. */
export interface StreamInspectionInfo {
  supported: boolean;
  /** Refused because of copy protection. */
  drm: boolean;
  reason?: string;
  variants: StreamVariantInfo[];
  audio: StreamAudioInfo[];
  durationMs?: number;
  estimatedBytes?: number;
}

export interface DetectedStream {
  id: string;
  tabId: number;
  url: string;
  host: string;
  label: string;
  kind: StreamKind;
  contentType: string;
  contentLength?: number;
  referrer?: string;
  seenAt: number;
  inspection?: StreamInspectionInfo;
}

export interface StreamStoreState {
  entries: DetectedStream[];
}

export function emptyStreamStore(): StreamStoreState {
  return { entries: [] };
}

function getHeader(
  headers: ReadonlyArray<{ name: string; value?: string }> | undefined,
  name: string,
): string {
  if (!headers) return "";
  const lower = name.toLowerCase();
  for (const h of headers) {
    if (h.name.toLowerCase() === lower && typeof h.value === "string") {
      return h.value;
    }
  }
  return "";
}

function stripMimeParams(raw: string): string {
  return (raw.split(";")[0] ?? "").trim().toLowerCase();
}

function deriveStreamLabel(parsed: URL): string {
  const seg = parsed.pathname.split("/").pop() ?? "";
  if (seg && seg !== "." && seg !== "..") {
    try {
      return decodeURIComponent(seg).slice(0, 120);
    } catch {
      return seg.slice(0, 120);
    }
  }
  return parsed.hostname;
}

/**
 * Classifies an HTTP response observed via `webRequest.onHeadersReceived` (100% network-free).
 * Returns `null` for non-media responses or tiny progressive media (`< 512 KiB`).
 */
export function classifyStreamResponse(details: {
  tabId: number;
  url: string;
  statusCode?: number;
  responseHeaders?: ReadonlyArray<{ name: string; value?: string }>;
  documentUrl?: string;
  initiator?: string;
  nowMs?: number;
}): DetectedStream | null {
  if (details.tabId < 0) return null;
  if (typeof details.statusCode === "number" && (details.statusCode < 200 || details.statusCode >= 400)) {
    return null;
  }
  const parsed = parseHttpUrl(details.url);
  if (!parsed) return null;
  const hostLower = parsed.hostname.toLowerCase();
  const pathLower = parsed.pathname.toLowerCase();
  // Adaptive DASH/MSE chunk requests (YouTube `googlevideo.com/videoplayback`, Vimeo
  // `vod-adaptive-*.vimeocdn.com`, or byte-range chunk URLs with `?range=`) are track-split
  // fragments rather than standalone files; the in-page picker handles them cleanly via the
  // page URL or manifest instead.
  if (
    ((hostLower === "googlevideo.com" || hostLower.endsWith(".googlevideo.com")) &&
      pathLower.startsWith("/videoplayback")) ||
    hostLower.includes("vod-adaptive") ||
    parsed.searchParams.has("range")
  ) {
    return null;
  }
  const mime = stripMimeParams(getHeader(details.responseHeaders, "content-type"));
  const lenRaw = getHeader(details.responseHeaders, "content-length").trim();
  const contentLength = /^\d+$/.test(lenRaw) ? Number.parseInt(lenRaw, 10) : undefined;

  let kind: StreamKind;
  if (
    pathLower.endsWith(".m3u8") ||
    mime === "application/vnd.apple.mpegurl" ||
    mime === "application/x-mpegurl" ||
    mime === "audio/mpegurl"
  ) {
    kind = "hls";
  } else if (pathLower.endsWith(".mpd") || mime === "application/dash+xml") {
    kind = "dash";
  } else if (mime.startsWith("video/")) {
    if (contentLength === undefined || contentLength < MIN_PROGRESSIVE_MEDIA_BYTES) return null;
    kind = "video";
  } else if (mime.startsWith("audio/")) {
    if (contentLength === undefined || contentLength < MIN_PROGRESSIVE_MEDIA_BYTES) return null;
    kind = "audio";
  } else {
    return null;
  }

  const refCandidate = details.documentUrl ?? details.initiator ?? "";
  const refParsed = refCandidate ? parseHttpUrl(refCandidate) : null;
  const seenAt = details.nowMs ?? Date.now();
  return {
    id: `st-${details.tabId}-${parsed.href.length}-${hashShort(parsed.href)}`,
    tabId: details.tabId,
    url: parsed.href,
    host: parsed.hostname.toLowerCase(),
    label: deriveStreamLabel(parsed),
    kind,
    contentType: mime,
    ...(contentLength !== undefined ? { contentLength } : {}),
    ...(refParsed ? { referrer: refParsed.href } : {}),
    seenAt,
  };
}

/** A video file that a page names itself, in the form of a detected one. */
export function describeVideo(tabId: number, url: URL, pageUrl: string | undefined): DetectedStream {
  const referrer = pageUrl ? parseHttpUrl(pageUrl) : null;
  return {
    id: `st-${tabId}-${url.href.length}-${hashShort(url.href)}`,
    tabId,
    url: url.href,
    host: url.hostname.toLowerCase(),
    label: deriveStreamLabel(url),
    kind: "video",
    contentType: "",
    ...(referrer ? { referrer: referrer.href } : {}),
    seenAt: Date.now(),
  };
}

function hashShort(input: string): string {
  let h = 2166136261;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(16);
}

/** Canonical deduplication key: collapses repeated progressive media requests that only differ by query params. */
function streamDedupKey(entry: Pick<DetectedStream, "url" | "kind">): string {
  if (entry.kind === "hls" || entry.kind === "dash") return entry.url;
  try {
    const u = new URL(entry.url);
    return `${u.origin}${u.pathname}`;
  } catch {
    return entry.url;
  }
}

/** Inserts/refreshes a stream entry enforcing `<= 20` per tab and `<= 100` global LRU bounds. */
export function recordStreamEntry(
  state: StreamStoreState,
  entry: DetectedStream,
): StreamStoreState {
  const key = streamDedupKey(entry);
  const withoutDup = state.entries.filter(
    (e) => !(e.tabId === entry.tabId && streamDedupKey(e) === key),
  );
  const existing = state.entries.find(
    (e) => e.tabId === entry.tabId && streamDedupKey(e) === key,
  );
  const merged: DetectedStream = existing?.inspection
    ? { ...entry, inspection: existing.inspection }
    : entry;

  let next = [...withoutDup, merged];

  // Enforce per-tab cap (`<= 20` LRU).
  const tabEntries = next.filter((e) => e.tabId === entry.tabId);
  if (tabEntries.length > MAX_STREAMS_PER_TAB) {
    const dropCount = tabEntries.length - MAX_STREAMS_PER_TAB;
    const dropIds = new Set(tabEntries.slice(0, dropCount).map((e) => e.url));
    next = next.filter((e) => !(e.tabId === entry.tabId && dropIds.has(e.url)));
  }

  // Enforce global cap (`<= 100` LRU).
  if (next.length > MAX_STREAMS_GLOBAL) {
    next = next.slice(next.length - MAX_STREAMS_GLOBAL);
  }
  return { entries: next };
}

export function evictTabStreams(state: StreamStoreState, tabId: number): StreamStoreState {
  const filtered = state.entries.filter((e) => e.tabId !== tabId);
  return filtered.length === state.entries.length ? state : { entries: filtered };
}

export function getTabStreams(state: StreamStoreState, tabId: number): DetectedStream[] {
  return state.entries.filter((e) => e.tabId === tabId).reverse();
}

export function attachStreamInspection(
  state: StreamStoreState,
  tabId: number,
  url: string,
  inspection: StreamInspectionInfo,
): StreamStoreState {
  return {
    entries: state.entries.map((e) =>
      e.tabId === tabId && e.url === url ? { ...e, inspection } : e,
    ),
  };
}

/** Fail-closed guard: never enqueue a stream that was refused, for DRM or another reason. */
export function canSendStream(entry: Pick<DetectedStream, "inspection">): boolean {
  return entry.inspection?.supported !== false;
}

/** Segmented streams go to the stream engine; progressive files are plain downloads. */
export function isSegmented(entry: Pick<DetectedStream, "kind">): boolean {
  return entry.kind === "hls" || entry.kind === "dash";
}
