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
  /** The frame that asked for it. An advertisement plays in another one than the film. */
  frameId?: number;
  url: string;
  host: string;
  label: string;
  kind: StreamKind;
  contentType: string;
  /** The size of the whole file, also when the browser asked only for a part. */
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

/** After a jump in a video the browser asks for the rest only, so `Content-Range` names the real size. */
function fileSize(headers: ReadonlyArray<{ name: string; value?: string }> | undefined): number | undefined {
  const total = /^bytes\s[^/]*\/(\d+)$/i.exec(getHeader(headers, "content-range").trim())?.[1];
  const raw = total ?? getHeader(headers, "content-length").trim();
  return /^\d+$/.test(raw) ? Number.parseInt(raw, 10) : undefined;
}

/** A piece of one track, as YouTube, Vimeo and `?range=` players load it. It is no file of its own. */
function isFragment({ hostname, pathname, searchParams }: URL): boolean {
  const youtube = /(^|\.)googlevideo\.com$/i.test(hostname) && pathname.startsWith("/videoplayback");
  return youtube || hostname.includes("vod-adaptive") || searchParams.has("range");
}

/**
 * Classifies an HTTP response observed via `webRequest.onHeadersReceived` (100% network-free).
 * Returns `null` for non-media responses or tiny progressive media (`< 512 KiB`).
 */
export function classifyStreamResponse(details: {
  tabId: number;
  frameId?: number;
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
  const pathLower = parsed.pathname.toLowerCase();
  const mime = stripMimeParams(getHeader(details.responseHeaders, "content-type"));
  const contentLength = fileSize(details.responseHeaders);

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
  } else if (isFragment(parsed)) {
    return null;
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
    ...(details.frameId !== undefined ? { frameId: details.frameId } : {}),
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

/**
 * Whether two entries of a tab are the same thing. Players repeat the request for a file with another
 * token in the address. `video.php?id=1` and `video.php?id=2` are two files, which their sizes show.
 */
function isSameStream(a: DetectedStream, b: DetectedStream): boolean {
  if (a.tabId !== b.tabId) return false;
  if (a.url === b.url) return true;
  if (isSegmented(a) || isSegmented(b) || a.contentLength !== b.contentLength) return false;
  return a.url.split(/[?#]/)[0] === b.url.split(/[?#]/)[0];
}

/** Inserts/refreshes a stream entry enforcing `<= 20` per tab and `<= 100` global LRU bounds. */
export function recordStreamEntry(
  state: StreamStoreState,
  entry: DetectedStream,
): StreamStoreState {
  const withoutDup = state.entries.filter((e) => !isSameStream(e, entry));
  const existing = state.entries.find((e) => isSameStream(e, entry));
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
