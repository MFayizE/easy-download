import type { BypassHostRule, ExtensionSettings, TrustedHostRule } from "./types";

export const SETTINGS_STORAGE_KEY = "downdeck_settings_v1";
export const BYPASS_NEXT_KEY = "downdeck_bypass_next_until";
export const ONE_SHOT_BYPASS_MS = 10_000;
export const DEFAULT_MIN_SIZE_BYTES = 1024 * 1024; // 1 MiB
export const MAX_MIN_SIZE_BYTES = 10 * 1024 * 1024 * 1024; // 10 GiB
export const MIN_ALARM_SECS = 30;
export const MAX_ALARM_SECS = 300;
export const DEFAULT_ALARM_SECS = 60;
/** The newest entries stay, so that hiding the button on one more site always works. */
export const MAX_MUTED_VIDEO_HOSTS = 200;

export const DEFAULT_INCLUDE_EXTENSIONS: string[] = [
  "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst",
  "iso", "img", "dmg", "pkg", "deb", "rpm", "appimage",
  "exe", "msi", "msix", "apk",
  "mp4", "mkv", "webm", "mov", "avi", "mp3", "flac", "wav", "m4a", "ogg",
  "pdf", "epub", "bin",
];

export const DEFAULT_INCLUDE_MIMES: string[] = [
  "application/zip",
  "application/x-7z-compressed",
  "application/x-rar-compressed",
  "application/x-tar",
  "application/gzip",
  "application/x-iso9660-image",
  "application/x-msdownload",
  "application/vnd.microsoft.portable-executable",
  "application/x-apple-diskimage",
  "application/x-debian-package",
  "application/octet-stream",
  "video/",
  "audio/",
];

export function defaultSettings(): ExtensionSettings {
  return {
    captureEnabled: true,
    minSizeBytes: DEFAULT_MIN_SIZE_BYTES,
    includeExtensions: [...DEFAULT_INCLUDE_EXTENSIONS],
    excludeExtensions: ["html", "htm", "mhtml", "xhtml", "css", "js", "json", "xml", "svg"],
    includeMimes: [...DEFAULT_INCLUDE_MIMES],
    bypassHosts: [],
    trustedHosts: [],
    alarmPeriodSecs: DEFAULT_ALARM_SECS,
    videoButton: true,
    videoButtonMutedHosts: [],
  };
}

export function normalizeHost(raw: string): string | null {
  const trimmed = raw.trim().toLowerCase().replace(/\.$/, "");
  if (!trimmed || trimmed.length > 253) return null;
  if (/[\s/\\@:?#]/.test(trimmed)) return null;
  if (!/^[a-z0-9._-]+$/.test(trimmed)) return null;
  return trimmed;
}

function normalizeList(input: unknown, fallback: string[]): string[] {
  if (!Array.isArray(input)) return [...fallback];
  const out = new Set<string>();
  for (const item of input) {
    if (typeof item === "string") {
      const clean = item.trim().toLowerCase().replace(/^\./, "");
      if (clean && clean.length <= 64) out.add(clean);
    }
  }
  return [...out];
}

function normalizeHostRules(input: unknown): BypassHostRule[] {
  if (!Array.isArray(input)) return [];
  const out: BypassHostRule[] = [];
  const seen = new Set<string>();
  for (const item of input) {
    if (!item || typeof item !== "object") continue;
    const rec = item as Record<string, unknown>;
    if (typeof rec.host !== "string") continue;
    const host = normalizeHost(rec.host);
    if (!host) continue;
    const includeSubdomains = Boolean(rec.includeSubdomains);
    const key = `${host}|${includeSubdomains ? 1 : 0}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({ host, includeSubdomains });
  }
  return out;
}

function normalizeMutedHosts(input: unknown): string[] {
  if (!Array.isArray(input)) return [];
  const hosts = input.map((host) => (typeof host === "string" ? normalizeHost(host) : null));
  return [...new Set(hosts.filter((host) => host !== null))].slice(-MAX_MUTED_VIDEO_HOSTS);
}

export function sanitizeSettings(raw: unknown): ExtensionSettings {
  const d = defaultSettings();
  if (!raw || typeof raw !== "object") return d;
  const r = raw as Record<string, unknown>;
  const minSize =
    typeof r.minSizeBytes === "number" && Number.isFinite(r.minSizeBytes)
      ? Math.max(0, Math.min(MAX_MIN_SIZE_BYTES, Math.round(r.minSizeBytes)))
      : d.minSizeBytes;
  const alarm =
    typeof r.alarmPeriodSecs === "number" && Number.isFinite(r.alarmPeriodSecs)
      ? Math.max(MIN_ALARM_SECS, Math.min(MAX_ALARM_SECS, Math.round(r.alarmPeriodSecs)))
      : d.alarmPeriodSecs;
  return {
    captureEnabled: typeof r.captureEnabled === "boolean" ? r.captureEnabled : d.captureEnabled,
    minSizeBytes: minSize,
    includeExtensions: normalizeList(r.includeExtensions, d.includeExtensions),
    excludeExtensions: normalizeList(r.excludeExtensions, d.excludeExtensions),
    includeMimes: normalizeList(r.includeMimes, d.includeMimes),
    bypassHosts: normalizeHostRules(r.bypassHosts),
    trustedHosts: normalizeHostRules(r.trustedHosts),
    alarmPeriodSecs: alarm,
    videoButton: typeof r.videoButton === "boolean" ? r.videoButton : d.videoButton,
    videoButtonMutedHosts: normalizeMutedHosts(r.videoButtonMutedHosts),
  };
}

export function hostMatchesRules(host: string, rules: (BypassHostRule | TrustedHostRule)[]): boolean {
  const lower = host.trim().toLowerCase().replace(/\.$/, "");
  if (!lower) return false;
  for (const rule of rules) {
    if (lower === rule.host) return true;
    if (rule.includeSubdomains && lower.endsWith(`.${rule.host}`)) return true;
  }
  return false;
}

/** Whether an entry of the mute list covers a site: the site itself and what is below it, with or without `www.`. */
function mutes(entry: string, host: string): boolean {
  const site = entry.replace(/^www\./, "");
  return host === site || host.endsWith(`.${site}`);
}

/** Whether the person has hidden the button on videos on this site. */
export function isVideoButtonMuted(settings: Pick<ExtensionSettings, "videoButtonMutedHosts">, host: string): boolean {
  return settings.videoButtonMutedHosts.some((entry) => mutes(entry, host.toLowerCase()));
}

/** Hides the button on one site, or shows it again there. */
export function setVideoButtonMuted(settings: ExtensionSettings, host: string, muted: boolean): ExtensionSettings {
  const others = settings.videoButtonMutedHosts.filter((entry) => !mutes(entry, host.toLowerCase()));
  return { ...settings, videoButtonMutedHosts: muted ? [...others, host] : others };
}

export function isOneShotBypassActive(untilMs: number, nowMs = Date.now()): boolean {
  return Number.isFinite(untilMs) && untilMs > nowMs;
}
