import { lookupSafeGetEntry } from "./methodCache";
import { hostMatchesRules, isOneShotBypassActive } from "./settings";
import type { ClassifyResult, DownloadLike, ExtensionSettings, MethodCacheState } from "./types";

/**
 * Returns the effective download URL: `finalUrl` ONLY when non-empty, else `url`.
 * Never uses `??` because Chromium can report `finalUrl === ""` before redirects settle,
 * and Firefox omits `finalUrl` entirely.
 */
export function effectiveUrl(item: Pick<DownloadLike, "url" | "finalUrl">): string {
  return item.finalUrl && item.finalUrl.length > 0 ? item.finalUrl : item.url;
}

export function parseHttpUrl(raw: string): URL | null {
  if (!raw || raw.length > 8192) return null;
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) return null;
  }
  try {
    const u = new URL(raw);
    if (u.protocol !== "http:" && u.protocol !== "https:") return null;
    if (!u.hostname) return null;
    return u;
  } catch {
    return null;
  }
}

export function extractExtension(rawUrl: string, filename?: string): string {
  if (filename) {
    const base = filename.split(/[/\\]/).pop() ?? "";
    const dot = base.lastIndexOf(".");
    if (dot > 0 && dot < base.length - 1) {
      return base.slice(dot + 1).toLowerCase();
    }
  }
  const u = parseHttpUrl(rawUrl);
  if (!u) return "";
  const seg = u.pathname.split("/").pop() ?? "";
  const dot = seg.lastIndexOf(".");
  if (dot > 0 && dot < seg.length - 1) {
    return seg.slice(dot + 1).toLowerCase();
  }
  return "";
}

function mimeMatchesList(mime: string | undefined, list: string[]): boolean {
  if (!mime) return false;
  const lower = (mime.split(";")[0] ?? "").trim().toLowerCase();
  if (!lower) return false;
  return list.some((entry) => (entry.endsWith("/") ? lower.startsWith(entry) : lower === entry));
}

export interface ClassifyInput {
  item: DownloadLike;
  cache: MethodCacheState;
  settings: ExtensionSettings;
  permissionsGranted: boolean;
  bypassNextUntil: number;
  inFlightCount: number;
  maxInFlight?: number;
  nowMs?: number;
}

/**
 * Pure 9-rule download interception classifier (ADR-013 §6.3).
 * Returns `{ intercept: true }` ONLY when EVERY rule passes (positive all-GET evidence required).
 */
export function classify(input: ClassifyInput): ClassifyResult {
  const {
    item,
    cache,
    settings,
    permissionsGranted,
    bypassNextUntil,
    inFlightCount,
    maxInFlight = 4,
    nowMs = Date.now(),
  } = input;

  // Rule 1: Item must still be in_progress (caller re-reads via downloads.search immediately before acting).
  if (item.state !== "in_progress") return { intercept: false, reason: "not_in_progress" };
  // Rule 2: Never intercept incognito/private downloads.
  if (item.incognito) return { intercept: false, reason: "incognito" };
  // Rule 3: Never intercept downloads started by any extension.
  if (item.byExtensionId) return { intercept: false, reason: "extension_initiated" };
  // Rule 4: effectiveUrl must be valid http/https.
  const eff = effectiveUrl(item);
  const parsed = parseHttpUrl(eff);
  if (!parsed) return { intercept: false, reason: "unsupported_scheme" };
  const host = parsed.hostname.toLowerCase();
  const ext = extractExtension(eff, item.filename);

  // Rule 5: Size gate (>= minSizeBytes when known; include list when size unknown).
  const size = typeof item.totalBytes === "number" ? item.totalBytes : (item.fileSize ?? -1);
  if (size >= 0) {
    if (size < settings.minSizeBytes) {
      return { intercept: false, reason: "below_size_threshold" };
    }
  } else {
    const extAllowed = ext !== "" && settings.includeExtensions.includes(ext);
    const mimeAllowed = mimeMatchesList(item.mime, settings.includeMimes);
    if (!extAllowed && !mimeAllowed) {
      return { intercept: false, reason: "not_in_include_list" };
    }
  }

  // Rule 6: Global switch, bypass host list, exclude extension list, one-shot bypass.
  if (!settings.captureEnabled) return { intercept: false, reason: "capture_disabled" };
  if (hostMatchesRules(host, settings.bypassHosts)) {
    return { intercept: false, reason: "bypass_host" };
  }
  if (ext !== "" && settings.excludeExtensions.includes(ext)) {
    return { intercept: false, reason: "excluded_extension" };
  }
  if (isOneShotBypassActive(bypassNextUntil, nowMs)) {
    return { intercept: false, reason: "one_shot_bypass" };
  }

  // Rule 7: Positive all-GET evidence required from method cache.
  const safeGet = lookupSafeGetEntry(cache, item, nowMs);
  if (!safeGet) return { intercept: false, reason: "no_get_evidence" };

  // Rule 8: Optional webRequest + <all_urls> permissions granted.
  if (!permissionsGranted) return { intercept: false, reason: "permissions_missing" };

  // Rule 9: Max concurrent in-flight handoffs (default 4).
  if (inFlightCount >= maxInFlight) return { intercept: false, reason: "handoff_limit_reached" };

  return { intercept: true, reason: "ok", effectiveUrl: eff, host, ext };
}
