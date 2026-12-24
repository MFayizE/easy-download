import { effectiveUrl, parseHttpUrl } from "./classify";
import { isAuthLikeError } from "./credentials";
import { NativeClientError, type NativeReply } from "./nativePort";
import type { DownloadLike } from "./types";

/** The browser waits meanwhile, so a busy computer gets some time. */
export const ENQUEUE_DEADLINE_MS = 3_000;
export const REPLY_DEADLINE_MS = 1_500;
export const CONFIRM_POLL_INTERVAL_MS = 250;
export const CONFIRM_WINDOW_MS = 5_000;

export interface HandoffDeps {
  request(
    op: string,
    payload: Record<string, unknown>,
    timeoutMs: number,
    /** Gets the reply that comes after the time is over. */
    onLate?: (reply: NativeReply) => void,
  ): Promise<NativeReply>;
  /** Chromium keeps the connection of a paused download open. Firefox asks the server again. */
  pauseKeepsConnection: boolean;
  /** Take over only a file that Downdeck has compared with the one of the browser. */
  needsMatch: boolean;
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

/** The name that the browser has for the file. It is often still empty when a download starts. */
function browserFilename(item: DownloadLike): string {
  return (item.filename?.split(/[/\\]/).pop()?.trim() ?? "").slice(0, 255);
}

/** A name to show. Not for the daemon: it would use a guess instead of the name that the server gives. */
function guessFilename(item: DownloadLike, eff: string): string {
  const known = browserFilename(item);
  if (known) return known;
  try {
    const u = new URL(eff);
    const seg = decodeURIComponent(u.pathname.split("/").pop() ?? "").trim();
    if (seg && seg !== "." && seg !== "..") return seg.slice(0, 255);
  } catch {
    // Fall back to empty.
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
  const shownName = guessFilename(item, eff);

  // Otherwise both programs load the file until the hand-off is decided. `canResume` does not help
  // to decide in Chromium: there it is true only for a download that is already paused. A new
  // request, as Firefox makes one on resume, would lose a one-time link.
  let paused = false;
  if (deps.pauseKeepsConnection || item.canResume === true) {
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

  /** Tells whether Downdeck has given the download up. `kept`: it was already committed. */
  const takeBack = async (daemonId: string): Promise<"gone" | "kept" | "unknown"> => {
    try {
      await deps.request("abort_handoff", { id: daemonId }, REPLY_DEADLINE_MS);
      return "gone";
    } catch (err) {
      return err instanceof NativeClientError && err.code === "not_abortable" ? "kept" : "unknown";
    }
  };

  const abortAndFailOpen = async (
    daemonId: string,
    reason: string,
    authPromptHost?: string,
    result?: "gone" | "unknown",
  ): Promise<HandoffResult> => {
    const duplicatePossible = (result ?? (await takeBack(daemonId))) !== "gone";
    await resumeIfPaused();
    deps.onBadge("error");
    return {
      outcome: "fail_open",
      reason,
      daemonId,
      duplicatePossible,
      authPromptHost,
      filename: shownName || undefined,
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
  const knownName = browserFilename(item);
  if (knownName) itemPayload.filename_hint = knownName;
  if (typeof item.totalBytes === "number" && item.totalBytes > 0) {
    itemPayload.size_hint = item.totalBytes;
  }
  if (item.mime) itemPayload.mime_hint = item.mime;
  if (creds.headers && Object.keys(creds.headers).length > 0) {
    itemPayload.headers = creds.headers;
  }

  const takenOver = async (daemonId: string): Promise<HandoffResult> => {
    try {
      await deps.cancelBrowserDownload(item.id);
      await deps.eraseBrowserDownload(item.id);
    } catch {
      // Harmless duplicate if cancel fails after commit.
    }
    deps.onBadge("ok");
    return { outcome: "committed", reason: "ok", daemonId, filename: shownName || undefined };
  };

  let enqueueReply: NativeReply;
  try {
    enqueueReply = await deps.request(
      "enqueue",
      { source: "intercept", items: [itemPayload] },
      ENQUEUE_DEADLINE_MS,
      // The browser has gone on with the file by then, so Downdeck must not load it as well.
      (late) => {
        for (const { id } of Array.isArray(late.accepted) ? (late.accepted as { id?: unknown }[]) : []) {
          if (typeof id === "string") void takeBack(id);
        }
      },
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
      reply = await deps.request("confirm", { id: daemonId, commit: false }, REPLY_DEADLINE_MS);
    } catch (err) {
      const code = err instanceof NativeClientError ? err.code : "confirm_failed";
      const authHost =
        err instanceof NativeClientError && isAuthLikeError(code, err.http) ? host : undefined;
      return abortAndFailOpen(daemonId, code, authHost);
    }

    const state = typeof reply.state === "string" ? reply.state : "";
    const committable = Boolean(reply.committable);

    // An older connector does not compare the files, and says nothing about it.
    if (reply.matches === "no") return abortAndFailOpen(daemonId, "different_file");
    if (committable && deps.needsMatch && reply.matches !== "yes") {
      return abortAndFailOpen(daemonId, "unverified");
    }

    if (committable) {
      let commitReply: NativeReply;
      try {
        commitReply = await deps.request(
          "confirm",
          { id: daemonId, commit: true },
          REPLY_DEADLINE_MS,
        );
      } catch (err) {
        // Without an answer, only the attempt to take it back shows who has the download.
        const left = await takeBack(daemonId);
        if (left === "kept") return takenOver(daemonId);
        const code = err instanceof NativeClientError ? err.code : "commit_failed";
        return abortAndFailOpen(daemonId, code, undefined, left);
      }
      if (!commitReply.committed) {
        return abortAndFailOpen(daemonId, "commit_declined");
      }
      // Single commit point acknowledged: cancel and erase the browser download.
      return takenOver(daemonId);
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
