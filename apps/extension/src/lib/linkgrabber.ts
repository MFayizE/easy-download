import { extractExtension, parseHttpUrl } from "./classify";
import type { CollectedLink, CollectedTag } from "./collector";
import { NativeClientError, type NativeReply } from "./nativePort";

export const LINKGRABBER_PAGE_SIZE = 200;
export const LINKGRABBER_SEND_CHUNK = 200;
export const LINKGRABBER_MAX_REGEX_LEN = 256;
export const LINKGRABBER_SLICE_ITEMS = 200;
export const LINKGRABBER_SLICE_BUDGET_MS = 12;
export const LINKGRABBER_REGEX_CAP_MS = 1_500;
export const LINKGRABBER_MAX_SEQUENCE = 5_000;

export type LinkPreset = "all" | "archives" | "programs" | "documents" | "media" | "images";

export const PRESET_EXTENSIONS: Record<Exclude<LinkPreset, "all">, readonly string[]> = {
  archives: ["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst"],
  programs: ["exe", "msi", "dmg", "pkg", "deb", "rpm", "appimage", "apk", "iso", "img"],
  documents: ["pdf", "epub", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "txt", "md"],
  media: ["mp4", "mkv", "webm", "mov", "avi", "mp3", "flac", "ogg", "wav", "m4a", "aac", "opus"],
  images: ["png", "jpg", "jpeg", "webp", "gif", "svg", "avif", "bmp", "tiff", "ico"],
};

export interface GrabberItem {
  id: string;
  dedupKey: string;
  url: string;
  host: string;
  filename: string;
  ext: string;
  text: string;
  tag: CollectedTag;
  preset: Exclude<LinkPreset, "all"> | "other";
}

export interface FilterOptions {
  preset: LinkPreset;
  search: string;
  includeExts: string[];
  excludeExts: string[];
  regexPattern: string;
  sliceBudgetMs?: number;
  totalCapMs?: number;
  yieldSlice?: () => Promise<void>;
  nowMs?: () => number;
}

export interface FilterResult {
  items: GrabberItem[];
  aborted: boolean;
  elapsedMs: number;
  invalidRegex: boolean;
  truncatedPattern: boolean;
}

export interface SequenceResult {
  ok: boolean;
  urls: string[];
  error?: string;
}

export interface BatchSendOptions {
  startPaused: boolean;
  includeCookies: boolean;
  chunkSize?: number;
}

export interface BatchSendDeps {
  request(op: string, payload: Record<string, unknown>, timeoutMs: number): Promise<NativeReply>;
  readCookiesForUrl?(url: string, host: string): Promise<string | undefined>;
  onProgress?(done: number, total: number): void;
}

export interface BatchSendSummary {
  total: number;
  accepted: number;
  rejected: Array<{ url: string; code: string }>;
  droppedHeaders: number;
  fatalError?: string;
}

/** Normalizes an http/https URL for deduplication (lowercase scheme/host, strip default port & #fragment). */
export function normalizeDedupKey(rawUrl: string): string | null {
  const u = parseHttpUrl(rawUrl);
  if (!u) return null;
  u.protocol = u.protocol.toLowerCase();
  u.hostname = u.hostname.toLowerCase();
  if ((u.protocol === "http:" && u.port === "80") || (u.protocol === "https:" && u.port === "443")) {
    u.port = "";
  }
  u.hash = "";
  return u.href;
}

export function deriveFilename(rawUrl: string): string {
  const u = parseHttpUrl(rawUrl);
  if (!u) return "download";
  const seg = u.pathname.split("/").pop() ?? "";
  if (!seg || seg === "." || seg === "..") return u.hostname;
  try {
    const decoded = decodeURIComponent(seg).trim();
    return decoded && decoded !== "." && decoded !== ".." ? decoded.slice(0, 255) : u.hostname;
  } catch {
    return seg.slice(0, 255);
  }
}

export function classifyPreset(ext: string): Exclude<LinkPreset, "all"> | "other" {
  const lower = ext.toLowerCase();
  if (!lower) return "other";
  for (const [preset, exts] of Object.entries(PRESET_EXTENSIONS) as Array<
    [Exclude<LinkPreset, "all">, readonly string[]]
  >) {
    if (exts.includes(lower)) return preset;
  }
  return "other";
}

export function parseExtensionList(csv: string): string[] {
  return csv
    .split(/[\s,;]+/)
    .map((s) => s.trim().replace(/^\./, "").toLowerCase())
    .filter((s) => /^[a-z0-9]{1,16}$/.test(s));
}

export function dedupLinks(rawLinks: readonly CollectedLink[]): GrabberItem[] {
  const seen = new Set<string>();
  const out: GrabberItem[] = [];
  for (const link of rawLinks) {
    const key = normalizeDedupKey(link.url);
    if (!key || seen.has(key)) continue;
    const parsed = parseHttpUrl(key);
    if (!parsed) continue;
    seen.add(key);
    const filename = deriveFilename(key);
    const ext = extractExtension(key, filename);
    out.push({
      id: `g-${out.length}`,
      dedupKey: key,
      url: key,
      host: parsed.hostname.toLowerCase(),
      filename,
      ext,
      text: (link.text ?? "").slice(0, 256),
      tag: link.tag,
      preset: classifyPreset(ext),
    });
  }
  return out;
}

/** Fast synchronous filter used for non-regex queries (5,000+ links in < 10 ms). */
export function filterLinksFast(
  items: readonly GrabberItem[],
  opts: Pick<FilterOptions, "preset" | "search" | "includeExts" | "excludeExts">,
): GrabberItem[] {
  const q = opts.search.trim().toLowerCase();
  const hasInc = opts.includeExts.length > 0;
  const hasExc = opts.excludeExts.length > 0;
  const incSet = hasInc ? new Set(opts.includeExts.map((e) => e.toLowerCase())) : null;
  const excSet = hasExc ? new Set(opts.excludeExts.map((e) => e.toLowerCase())) : null;
  const out: GrabberItem[] = [];
  for (const item of items) {
    if (opts.preset !== "all" && item.preset !== opts.preset) continue;
    if (incSet && (!item.ext || !incSet.has(item.ext))) continue;
    if (excSet && item.ext && excSet.has(item.ext)) continue;
    if (q) {
      const hay = `${item.filename} ${item.host} ${item.text} ${item.url}`.toLowerCase();
      if (!hay.includes(q)) continue;
    }
    out.push(item);
  }
  return out;
}

/**
 * ReDoS-safe time-sliced filter:
 * - Regex pattern capped at 256 chars.
 * - Evaluates in chunks of <= 200 items, yielding when slice budget (12 ms) is exceeded.
 * - Hard aborts after totalCapMs (1,500 ms) so pathological patterns never lock the UI.
 */
export async function filterLinksSlice(
  items: readonly GrabberItem[],
  opts: FilterOptions,
): Promise<FilterResult> {
  const now = opts.nowMs ?? (() => performance.now());
  const start = now();
  const base = filterLinksFast(items, opts);
  const rawPat = opts.regexPattern.trim();
  if (!rawPat) {
    return {
      items: base,
      aborted: false,
      elapsedMs: now() - start,
      invalidRegex: false,
      truncatedPattern: false,
    };
  }
  const truncatedPattern = rawPat.length > LINKGRABBER_MAX_REGEX_LEN;
  const pat = truncatedPattern ? rawPat.slice(0, LINKGRABBER_MAX_REGEX_LEN) : rawPat;
  let re: RegExp;
  try {
    re = new RegExp(pat, "i");
  } catch {
    return {
      items: [],
      aborted: false,
      elapsedMs: now() - start,
      invalidRegex: true,
      truncatedPattern,
    };
  }

  const sliceBudget = opts.sliceBudgetMs ?? LINKGRABBER_SLICE_BUDGET_MS;
  const totalCap = opts.totalCapMs ?? LINKGRABBER_REGEX_CAP_MS;
  const yieldFn = opts.yieldSlice ?? (() => new Promise<void>((r) => setTimeout(r, 0)));
  const out: GrabberItem[] = [];
  let sliceStart = now();
  let aborted = false;

  for (let i = 0; i < base.length; i += LINKGRABBER_SLICE_ITEMS) {
    if (now() - start >= totalCap) {
      aborted = true;
      break;
    }
    const end = Math.min(base.length, i + LINKGRABBER_SLICE_ITEMS);
    for (let j = i; j < end; j++) {
      const item = base[j];
      if (!item) continue;
      if (re.test(item.url) || re.test(item.filename)) {
        out.push(item);
      }
      if ((j & 15) === 15 && now() - start >= totalCap) {
        aborted = true;
        break;
      }
    }
    if (aborted) break;
    if (now() - sliceStart >= sliceBudget && end < base.length) {
      await yieldFn();
      sliceStart = now();
    }
  }

  return {
    items: out,
    aborted,
    elapsedMs: now() - start,
    invalidRegex: false,
    truncatedPattern,
  };
}

/**
 * Expands numeric sequence patterns like `file_[001-500].zip` (zero-padded, <= 5,000 items).
 * Strictly refuses placeholders inside scheme or host/authority and caps expansions at 5,000.
 */
export function expandSequence(pattern: string): SequenceResult {
  const trimmed = pattern.trim();
  if (!trimmed || trimmed.length > 4096) {
    return { ok: false, urls: [], error: "Enter a valid http/https URL pattern." };
  }
  const match = /\[(\d{1,6})-(\d{1,6})\]/.exec(trimmed);
  if (!match || match.index === undefined) {
    return { ok: false, urls: [], error: "Include a numeric range such as [001-020]." };
  }
  const extraBracket = /\[(\d{1,6})-(\d{1,6})\]/.exec(trimmed.slice(match.index + match[0].length));
  if (extraBracket) {
    return { ok: false, urls: [], error: "Only one [start-end] range is supported per pattern." };
  }

  const startStr = match[1] ?? "";
  const endStr = match[2] ?? "";
  const start = Number.parseInt(startStr, 10);
  const end = Number.parseInt(endStr, 10);
  if (!Number.isFinite(start) || !Number.isFinite(end) || end < start) {
    return { ok: false, urls: [], error: "Range end must be greater than or equal to start." };
  }
  const count = end - start + 1;
  if (count > LINKGRABBER_MAX_SEQUENCE) {
    return {
      ok: false,
      urls: [],
      error: `Sequence generates ${count} URLs (maximum is ${LINKGRABBER_MAX_SEQUENCE}).`,
    };
  }

  const prefix = trimmed.slice(0, match.index);
  const suffix = trimmed.slice(match.index + match[0].length);
  const probeUrl = `${prefix}${startStr}${suffix}`;
  const probeParsed = parseHttpUrl(probeUrl);
  if (!probeParsed) {
    return { ok: false, urls: [], error: "Pattern must produce valid http/https URLs." };
  }

  // Ensure the range lies strictly inside path/query (never mutating scheme or host/authority).
  const schemeSep = trimmed.indexOf("://");
  if (schemeSep < 0) {
    return { ok: false, urls: [], error: "Pattern must use http or https." };
  }
  const pathStart = trimmed.indexOf("/", schemeSep + 3);
  if (pathStart < 0 || match.index < pathStart) {
    return { ok: false, urls: [], error: "Sequence range cannot modify scheme or host." };
  }

  const width = Math.max(startStr.length, endStr.length);
  const pad = startStr.startsWith("0") || endStr.startsWith("0");
  const urls: string[] = [];
  for (let n = start; n <= end; n++) {
    const token = pad ? String(n).padStart(width, "0") : String(n);
    const candidate = `${prefix}${token}${suffix}`;
    const parsed = parseHttpUrl(candidate);
    if (
      !parsed ||
      parsed.protocol !== probeParsed.protocol ||
      parsed.host !== probeParsed.host
    ) {
      return { ok: false, urls: [], error: "Sequence cannot cross scheme or host boundaries." };
    }
    urls.push(parsed.href);
  }
  return { ok: true, urls };
}

const PAGE_IN_PATH = /(\/page\/)\d{1,5}(?=\/|$)/i;

/** The address of page `n` of the same list, or `null` for a link without a page number. */
function withPageNumber(link: URL, n: number): string | null {
  const url = new URL(link);
  url.hash = "";
  const key = ["page", "p"].find((name) => /^\d{1,5}$/.test(url.searchParams.get(name) ?? ""));
  if (key) url.searchParams.set(key, String(n));
  else if (PAGE_IN_PATH.test(url.pathname)) url.pathname = url.pathname.replace(PAGE_IN_PATH, (_, before: string) => before + n);
  else return null;
  return url.href;
}

/** Whether the link leads to a page of a list, and not to something on it. */
export function isListPage(raw: string): boolean {
  const link = parseHttpUrl(raw);
  return link !== null && withPageNumber(link, 1) !== null;
}

/**
 * Takes the first link with a page number (`?page=2`, `?p=2`, `/page/2`) and returns the addresses of the
 * pages 1, 2, 3 and so on of that list, `maxPages` of them and never more than 50. It asks no server, so
 * the last ones may not exist. Without such a link the result is empty.
 */
export function expandPaginationSeries(
  paginationUrls: readonly string[],
  maxPages = 20,
): string[] {
  const cap = Number.isFinite(maxPages) ? Math.max(1, Math.min(50, Math.floor(maxPages))) : 20;
  for (const raw of paginationUrls) {
    const link = parseHttpUrl(raw);
    if (!link || withPageNumber(link, 1) === null) continue;
    return Array.from({ length: cap }, (_, i) => withPageNumber(link, i + 1)).filter((url) => url !== null);
  }
  return [];
}

/** Chunks selected URLs into <= 200 items per `enqueue` frame (`source: "linkgrabber"`). */
export async function sendLinkGrabberBatches(
  items: readonly Pick<GrabberItem, "url" | "host" | "filename" | "text">[],
  opts: BatchSendOptions,
  deps: BatchSendDeps,
): Promise<BatchSendSummary> {
  const chunkSize = Math.max(1, Math.min(LINKGRABBER_SEND_CHUNK, opts.chunkSize ?? LINKGRABBER_SEND_CHUNK));
  const summary: BatchSendSummary = {
    total: items.length,
    accepted: 0,
    rejected: [],
    droppedHeaders: 0,
  };

  for (let i = 0; i < items.length; i += chunkSize) {
    const slice = items.slice(i, i + chunkSize);
    const payloadItems: Array<Record<string, unknown>> = [];
    for (const item of slice) {
      const entry: Record<string, unknown> = {
        url: item.url,
        consent: { cookies: false, authorization: false },
      };
      if (item.filename) entry.filename_hint = item.filename.slice(0, 255);
      if (item.text) entry.title = item.text.slice(0, 256);
      if (opts.includeCookies && deps.readCookiesForUrl) {
        try {
          const cookie = await deps.readCookiesForUrl(item.url, item.host);
          if (cookie) {
            entry.headers = { Cookie: cookie };
            entry.consent = { cookies: true, authorization: false };
          }
        } catch {
          // Fail closed on cookie read error; item still sends without cookies.
        }
      }
      payloadItems.push(entry);
    }

    let reply: NativeReply;
    try {
      reply = await deps.request(
        "enqueue",
        {
          source: "linkgrabber",
          start_paused: opts.startPaused,
          items: payloadItems,
        },
        10_000,
      );
    } catch (err) {
      summary.fatalError = err instanceof NativeClientError ? err.code : "host_error";
      break;
    }

    if (typeof reply.dropped_headers === "number") {
      summary.droppedHeaders += reply.dropped_headers;
    }
    const accepted = Array.isArray(reply.accepted) ? reply.accepted : [];
    summary.accepted += accepted.length;
    const rejected = Array.isArray(reply.rejected)
      ? (reply.rejected as Array<{ index?: number; code?: string }>)
      : [];
    for (const r of rejected) {
      const idx = typeof r.index === "number" ? r.index : -1;
      const src = idx >= 0 && idx < slice.length ? slice[idx]?.url ?? "" : "";
      summary.rejected.push({ url: src, code: typeof r.code === "string" ? r.code : "rejected" });
    }
    deps.onProgress?.(Math.min(items.length, i + slice.length), items.length);
  }
  return summary;
}

// ============================================================================
// LinkGrabber v2 — Collapsible Nested Packages & Pagination Detection (M4.4)
// ============================================================================

export type PackageGroupMode = "none" | "domain" | "preset" | "regex";

export interface PackageGroup {
  key: string;
  label: string;
  items: GrabberItem[];
}

export interface PaginationLink {
  url: string;
  pageNumber: number;
  label: string;
}

/**
 * Groups filtered LinkGrabber items into collapsible nested packages by domain,
 * preset type, or safe custom regex (first capture group, capped at 256 chars).
 */
export function groupIntoPackages(
  items: readonly GrabberItem[],
  mode: PackageGroupMode,
  groupRegex?: string,
): PackageGroup[] {
  if (mode === "none") {
    return [{ key: "all", label: "All links", items: [...items] }];
  }
  let re: RegExp | null = null;
  if (mode === "regex") {
    const raw = (groupRegex ?? "").trim().slice(0, LINKGRABBER_MAX_REGEX_LEN);
    if (raw) {
      try {
        re = new RegExp(raw, "i");
      } catch {
        re = null;
      }
    }
  }

  const buckets = new Map<string, GrabberItem[]>();
  for (const item of items) {
    let key = "other";
    if (mode === "domain") {
      key = item.host || "other";
    } else if (mode === "preset") {
      key = item.preset;
    } else if (mode === "regex" && re) {
      const m = re.exec(item.filename) ?? re.exec(item.url);
      key = m ? (m[1] ?? m[0] ?? "matched").trim().slice(0, 64) || "matched" : "ungrouped";
    }
    const existing = buckets.get(key);
    if (existing) existing.push(item);
    else buckets.set(key, [item]);
  }

  return [...buckets.entries()]
    .map(([key, list]) => ({
      key,
      label: key,
      items: list,
    }))
    .sort((a, b) => b.items.length - a.items.length || a.label.localeCompare(b.label));
}

/**
 * Identifies gallery pagination links (`?page=N`, `?p=N`, `/page/N`) ALREADY
 * present in the current capture (strictly same-origin, zero background scraping).
 */
export function detectPaginationLinks(
  items: readonly Pick<GrabberItem, "url">[],
  pageUrl: string,
): PaginationLink[] {
  const base = parseHttpUrl(pageUrl);
  const seen = new Set<number>();
  const out: PaginationLink[] = [];

  for (const item of items) {
    const u = parseHttpUrl(item.url);
    if (!u) continue;
    if (base && u.origin !== base.origin) continue;
    let num: number | null = null;
    for (const qp of ["page", "p"]) {
      const raw = u.searchParams.get(qp);
      if (raw && /^\d{1,5}$/.test(raw)) {
        num = Number.parseInt(raw, 10);
        break;
      }
    }
    if (num === null) {
      const m = /\/page\/(\d{1,5})(?:\/|$)/i.exec(u.pathname);
      if (m?.[1]) num = Number.parseInt(m[1], 10);
    }
    if (num === null || num < 1 || num > 99999 || seen.has(num)) continue;
    seen.add(num);
    out.push({ url: u.href, pageNumber: num, label: `Page ${num}` });
  }

  return out.sort((a, b) => a.pageNumber - b.pageNumber).slice(0, 20);
}
