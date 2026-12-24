/** Formatting helpers per docs/design/MASTER.md §3. */

import type { SignatureView } from "./types";

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes < 0) {
    return "—";
  }
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  const mib = kib / 1024;
  if (mib < 1024) return `${mib.toFixed(1)} MiB`;
  const gib = mib / 1024;
  return `${gib.toFixed(1)} GiB`;
}

export function formatSpeed(bps: number | null | undefined): string {
  if (!bps || !Number.isFinite(bps) || bps <= 0) return "—";
  const mbs = bps / 1_000_000;
  if (mbs >= 1) return `${mbs.toFixed(1)} MB/s`;
  const kbs = bps / 1_000;
  return `${kbs.toFixed(0)} KB/s`;
}

export function formatEta(secs: number | null | undefined): string {
  if (secs === null || secs === undefined || !Number.isFinite(secs) || secs < 0) {
    return "—";
  }
  const s = Math.round(secs);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  const remS = s % 60;
  if (m < 60) return `${m}m ${String(remS).padStart(2, "0")}s`;
  const h = Math.floor(m / 60);
  const remM = m % 60;
  return `${h}h ${String(remM).padStart(2, "0")}m`;
}

export function formatPercent(downloaded: number, total: number | null): number {
  if (!total || total <= 0) return 0;
  return Math.max(0, Math.min(100, (downloaded / total) * 100));
}

export function formatTime(epochMs: number): string {
  if (!epochMs || !Number.isFinite(epochMs)) return "—";
  const d = new Date(epochMs);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

export function formatProtocol(proto: string | undefined): string {
  if (!proto) return "—";
  const p = proto.toLowerCase();
  if (p === "h1" || p === "h2" || p === "h3") return p.toUpperCase();
  return "—";
}

/** What a minisign check says, in one line. */
export function formatSignature(signature: SignatureView): string {
  const key = signature.keyId ?? "unknown";
  switch (signature.status) {
    case "verified":
      return `Verified with the approved key ${signature.keyName ?? ""} (${key})`;
    case "not_verified":
      return `Present, not verified: key ${key} is not approved`;
    case "unsupported":
      return "Present, not verified: this signature format is not supported";
    case "failed":
      return "Failed: the file or its signature was changed. The file is not opened, extracted or used.";
    case "none":
      return "No signature found";
  }
}

const POSTPROC_LABELS: Record<string, string> = {
  running: "Checks and actions are running…",
  ok: "Checks and actions finished",
  completed_with_warnings: "Finished with warnings",
  blocked: "Stopped by a check",
  interrupted: "Interrupted before it finished",
};

export function formatPostproc(status: string, message?: string | null): string {
  const label = POSTPROC_LABELS[status] ?? status;
  return message ? `${label}: ${message}` : label;
}

export function formatStateLabel(
  state: string,
  pauseReason?: string | null,
  errorCode?: string | null,
): string {
  if (state === "AwaitingRefresh") return "Link expired";
  if (state === "Paused" && pauseReason === "metered") return "Metered pause";
  if (state === "Queued" && errorCode) return "Trying again";
  return state;
}

export function stateTone(state: string): "success" | "warning" | "danger" | "info" | "muted" {
  switch (state) {
    case "Completed":
      return "success";
    case "AwaitingRefresh":
      return "warning";
    case "Failed":
      return "danger";
    case "Running":
    case "Probing":
    case "Verifying":
    case "Finalizing":
      return "info";
    default:
      return "muted";
  }
}

/** Why a download failed or waits, without the technical part. */
export const shortReason = (message: string | null | undefined): string =>
  message?.split(" Details: ")[0] ?? "";

/** The time of day, now. */
export const clockTime = (): string => new Date().toLocaleTimeString();
