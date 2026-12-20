import { effectiveUrl, parseHttpUrl } from "./classify";
import { isAuthLikeError } from "./credentials";
import { NativeClientError, type NativeReply } from "./nativePort";
import type { DownloadLike } from "./types";

export const ENQUEUE_DEADLINE_MS = 1_500;
export const CONFIRM_POLL_INTERVAL_MS = 250;
export const CONFIRM_WINDOW_MS = 5_000;

export interface HandoffDeps {
  request(
    op: string,
    payload: Record<string, unknown>,
    timeoutMs: number,
  ): Promise<NativeReply>;
  pauseBrowserDownload(id: number): Promise<void>;
  resumeBrowserDownload(id: number): Promise<void>;
  cancelBrowserDownload(id: number): Promise<void>;
  eraseBrowserDownload(id: number): Promise<void>;
  readHeaders(
    effUrl: string,
    host: string,
    item: DownloadLike,
  ): Promise<{ headers?: Record<string, string>; consent: { cookies: boolean; authorization: boolean } }>;
  onBadge(kind: "ok" | "error"): void;
  sleep?: (ms: number) => Promise<void>;
  now?: () => number;
}

export interface HandoffResult {
  outcome: "committed" | "fail_open";
  reason: string;
  daemonId?: string;
  duplicatePossible?: boolean;
  authPromptHost?: string;
  filename?: string;
}

function defaultSleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function guessFilename(item: DownloadLike, eff: string): string {
  if (item.filename) {
    const base = item.filename.split(/[/\\]/).pop()?.trim();
    if (base) return base.slice(0, 255);
  }
  try {
    const u = new URL(eff);
    const seg = decodeURIComponent(u.pathname.split("/").pop() ?? "").trim();
    if (seg && seg !== "." && seg !== "..") return seg.slice(0, 255);
  } catch {
    // Fall back to empty (no hint).
  }
  return "";
}

/**
 * Commit-after-confirm hand-off state machine (ADR-013 §6.5):
 * - Browser download is NEVER cancelled until the host acknowledges `confirm { commit: true }`.
 * - `queue_full` and `Queued` fail open immediately (zero 5 s wait).
 * - Every failure after `enqueue` calls `abort_handoff` FIRST before resuming the browser copy.
 */
export async function executeHandoff(
  item: DownloadLike,
  host: string,
  deps: HandoffDeps,
): Promise<HandoffResult> {
  const sleep = deps.sleep ?? defaultSleep;
  const now = deps.now ?? Date.now;
  const eff = effectiveUrl(item);
  const filenameHint = guessFilename(item, eff);

  // Spike S4 verified `canResume` starts false in onCreated on Edge/Brave 159;
  // only pause when the browser explicitly reports `canResume === true`.
  let paused = false;
  if (item.canResume === true) {
    try {
      await deps.pauseBrowserDownload(item.id);
      paused = true;
    } catch {
      paused = false;
    }
  }

  const resumeIfPaused = async () => {
    if (!paused) return;
    paused = false;
    try {
      await deps.resumeBrowserDownload(item.id);
    } catch {
      // Browser copy may already have completed or been cancelled by user.
    }
  };

  const abortAndFailOpen = async (
    daemonId: string,
    reason: string,
    authPromptHost?: string,
  ): Promise<HandoffResult> => {
    let duplicatePossible = false;
    try {
      await deps.request("abort_handoff", { id: daemonId }, ENQUEUE_DEADLINE_MS);
    } catch {
      duplicatePossible = true;
    }
    await resumeIfPaused();
    deps.onBadge("error");
    return {
      outcome: "fail_open",
      reason,
      daemonId,
      duplicatePossible,
      authPromptHost,
      filename: filenameHint || undefined,
    };
  };

  const creds = await deps.readHeaders(eff, host, item);
  const itemPayload: Record<string, unknown> = {
    url: eff,
    consent: creds.consent,
  };
  if (item.referrer && parseHttpUrl(item.referrer) !== null) {
    itemPayload.referrer = item.referrer;
  }
  if (filenameHint) itemPayload.filename_hint = filenameHint;
  if (typeof item.totalBytes === "number" && item.totalBytes >= 0) {
    itemPayload.size_hint = item.totalBytes;
  }
  if (item.mime) itemPayload.mime_hint = item.mime;
  if (creds.headers && Object.keys(creds.headers).length > 0) {
    itemPayload.headers = creds.headers;
  }

  let enqueueReply: NativeReply;
  try {
    enqueueReply = await deps.request(
      "enqueue",
      { source: "intercept", items: [itemPayload] },
      ENQUEUE_DEADLINE_MS,
    );
  } catch (err) {
    await resumeIfPaused();
    deps.onBadge("error");
    const code = err instanceof NativeClientError ? err.code : "host_error";
    return { outcome: "fail_open", reason: code };
  }

  const accepted = Array.isArray(enqueueReply.accepted)
    ? (enqueueReply.accepted as Array<Record<string, unknown>>)
    : [];
  const rejected = Array.isArray(enqueueReply.rejected)
    ? (enqueueReply.rejected as Array<Record<string, unknown>>)
    : [];

  if (accepted.length === 0) {
    await resumeIfPaused();
    deps.onBadge("error");
    const rejCode = typeof rejected[0]?.code === "string" ? rejected[0].code : "rejected";
    return { outcome: "fail_open", reason: rejCode };
  }

  const first = accepted[0];
  if (!first) {
    await resumeIfPaused();
    deps.onBadge("error");
    return { outcome: "fail_open", reason: "malformed_response" };
  }
  const daemonId = typeof first.id === "string" ? first.id : "";
  const initState = typeof first.state === "string" ? first.state : "";
  const initCommittable = Boolean(first.committable);

  if (!daemonId) {
    await resumeIfPaused();
    deps.onBadge("error");
    return { outcome: "fail_open", reason: "malformed_response" };
  }

  // Immediate abort on Queued (no 5 s wait; browser copy is already streaming).
  if (initState === "Queued" && !initCommittable) {
    return abortAndFailOpen(daemonId, "queued");
  }

  // Poll confirm every 250 ms up to 5 s until committable or terminal failure.
  const deadline = now() + CONFIRM_WINDOW_MS;
  while (now() <= deadline) {
    let reply: NativeReply;
    try {
      reply = await deps.request("confirm", { id: daemonId, commit: false }, ENQUEUE_DEADLINE_MS);
    } catch (err) {
      const code = err instanceof NativeClientError ? err.code : "confirm_failed";
      const authHost =
        err instanceof NativeClientError && isAuthLikeError(code, err.http) ? host : undefined;
      return abortAndFailOpen(daemonId, code, authHost);
    }

    const state = typeof reply.state === "string" ? reply.state : "";
    const committable = Boolean(reply.committable);

    if (committable) {
      let commitReply: NativeReply;
      try {
        commitReply = await deps.request(
          "confirm",
          { id: daemonId, commit: true },
          ENQUEUE_DEADLINE_MS,
        );
      } catch (err) {
        const code = err instanceof NativeClientError ? err.code : "commit_failed";
        return abortAndFailOpen(daemonId, code);
      }
      if (!commitReply.committed) {
        return abortAndFailOpen(daemonId, "commit_declined");
      }
      // Single commit point acknowledged: cancel and erase the browser download.
      try {
        await deps.cancelBrowserDownload(item.id);
        await deps.eraseBrowserDownload(item.id);
      } catch {
        // Harmless duplicate if cancel fails after commit.
      }
      deps.onBadge("ok");
      return {
        outcome: "committed",
        reason: "ok",
        daemonId,
        filename: filenameHint || undefined,
      };
    }

    if (state === "Queued") {
      return abortAndFailOpen(daemonId, "queued");
    }
    if (state === "Failed" || state === "Cancelled" || state === "AwaitingRefresh") {
      const authHost = state === "AwaitingRefresh" ? host : undefined;
      return abortAndFailOpen(daemonId, state.toLowerCase(), authHost);
    }

    await sleep(CONFIRM_POLL_INTERVAL_MS);
  }

  return abortAndFailOpen(daemonId, "confirm_timeout");
}
