import { effectiveUrl, parseHttpUrl } from "./classify";
import { NativeClientError, type NativeReply } from "./nativePort";
import type { AttentionSummary, DownloadLike } from "./types";

export const REFRESH_ARM_TTL_MS = 5 * 60 * 1_000;
export const ARMED_REFRESH_KEY = "downdeck_armed_refresh_v1";

export interface ArmedRefreshState {
  id: string;
  filename: string;
  host: string;
  referrer?: string;
  expiresAt: number;
  withCreds: boolean;
}

export interface SmartRefreshDeps {
  request(op: string, payload: Record<string, unknown>, timeoutMs: number): Promise<NativeReply>;
  cancelBrowserDownload(id: number): Promise<void>;
  eraseBrowserDownload(id: number): Promise<void>;
  readHeaders?(
    effUrl: string,
    host: string,
    item: DownloadLike,
    includeCookies: boolean,
  ): Promise<{ headers?: Record<string, string>; consent: { cookies: boolean; authorization: boolean } }>;
  onBadge?(kind: "ok" | "error"): void;
}

export interface SmartRefreshResult {
  outcome: "refreshed" | "mismatch" | "failed";
  verifiedBy?: string;
  message: string;
  browserCopyKept: boolean;
}

export function armRefreshState(
  item: Pick<AttentionSummary, "id" | "filename" | "host" | "referrer">,
  includeCookies: boolean,
  nowMs = Date.now(),
): ArmedRefreshState {
  const safeRef = validateRefreshReferrer(item.referrer);
  return {
    id: item.id,
    filename: item.filename,
    host: item.host,
    ...(safeRef ? { referrer: safeRef } : {}),
    expiresAt: nowMs + REFRESH_ARM_TTL_MS,
    withCreds: includeCookies,
  };
}

export function isArmedRefreshActive(
  state: ArmedRefreshState | null | undefined,
  nowMs = Date.now(),
): state is ArmedRefreshState {
  if (!state || typeof state.id !== "string" || typeof state.expiresAt !== "number") {
    return false;
  }
  return state.expiresAt > nowMs;
}

/**
 * Patch P6 guard: before calling `browser.tabs.create({ url: referrer })`, re-validate
 * strictly as http/https, <= 8 KiB, zero whitespace/control characters.
 */
export function validateRefreshReferrer(raw: string | undefined | null): string | null {
  if (typeof raw !== "string" || !raw) return null;
  const parsed = parseHttpUrl(raw);
  return parsed ? parsed.href : null;
}

function stripQueryAndBasename(raw: string): string {
  const noQuery = raw.split("?")[0] ?? raw;
  const noHash = noQuery.split("#")[0] ?? noQuery;
  const base = noHash.split(/[/\\]/).pop() ?? "";
  try {
    return decodeURIComponent(base).trim().toLowerCase();
  } catch {
    return base.trim().toLowerCase();
  }
}

/** Matches an incoming browser download to an armed expired download (case-insensitive, query-stripped). */
export function matchesArmedDownload(armed: ArmedRefreshState, item: DownloadLike): boolean {
  const expected = stripQueryAndBasename(armed.filename);
  if (!expected) return false;
  if (item.filename && stripQueryAndBasename(item.filename) === expected) return true;
  const eff = effectiveUrl(item);
  if (eff && stripQueryAndBasename(eff) === expected) return true;
  return false;
}

/**
 * Commit-after-confirm Smart Refresh flow:
 * - Only cancels/erases the browser download after daemon confirms `refresh` succeeded.
 * - On `409 RefreshIdentityMismatch`, keeps BOTH `.ddpart` and the browser download intact.
 */
export async function executeSmartRefresh(
  armed: ArmedRefreshState,
  item: DownloadLike,
  deps: SmartRefreshDeps,
): Promise<SmartRefreshResult> {
  const eff = effectiveUrl(item);
  const parsed = parseHttpUrl(eff);
  if (!parsed) {
    deps.onBadge?.("error");
    return {
      outcome: "failed",
      message: "Refreshed download URL must use http or https.",
      browserCopyKept: true,
    };
  }
  const host = parsed.hostname.toLowerCase();
  const creds = deps.readHeaders
    ? await deps.readHeaders(eff, host, item, armed.withCreds)
    : { consent: { cookies: false, authorization: false } };

  const payload: Record<string, unknown> = {
    id: armed.id,
    new_url: eff,
    consent: creds.consent,
  };
  const safeRef = validateRefreshReferrer(item.referrer ?? armed.referrer);
  if (safeRef) payload.referrer = safeRef;
  if (creds.headers && Object.keys(creds.headers).length > 0) {
    payload.headers = creds.headers;
  }

  let reply: NativeReply;
  try {
    reply = await deps.request("refresh", payload, 10_000);
  } catch (err) {
    deps.onBadge?.("error");
    if (
      err instanceof NativeClientError &&
      (err.http === 409 ||
        /mismatch|changed|409/i.test(err.code) ||
        /mismatch|changed/i.test(err.daemonCode ?? ""))
    ) {
      return {
        outcome: "mismatch",
        message: "That file doesn't match the one that expired — browser download kept.",
        browserCopyKept: true,
      };
    }
    const code = err instanceof NativeClientError ? err.code : "refresh_failed";
    return {
      outcome: "failed",
      message: `Refresh failed (${code}) — browser download kept.`,
      browserCopyKept: true,
    };
  }

  const verifiedBy = typeof reply.verified_by === "string" ? reply.verified_by : "verified";
  try {
    await deps.cancelBrowserDownload(item.id);
    await deps.eraseBrowserDownload(item.id);
  } catch {
    // Browser download may already have completed; daemon resume is already verified.
  }
  deps.onBadge?.("ok");
  return {
    outcome: "refreshed",
    verifiedBy,
    message: `Link refreshed (${verifiedBy}). Download resumed.`,
    browserCopyKept: false,
  };
}
