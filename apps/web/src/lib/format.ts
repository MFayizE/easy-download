/** Formatting helpers per docs/design/MASTER.md §3. */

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

const SAME_YEAR = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short" });
const OTHER_YEAR = new Intl.DateTimeFormat(undefined, {
  day: "numeric",
  month: "short",
  year: "numeric",
});

/** The time of today, and the day of anything older. */
export function formatWhen(epochMs: number, now = new Date()): string {
  if (!epochMs || !Number.isFinite(epochMs)) return "";
  const at = new Date(epochMs);
  if (at.toDateString() === now.toDateString()) {
    return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
  }
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (at.toDateString() === yesterday.toDateString()) return "Yesterday";
  return (at.getFullYear() === now.getFullYear() ? SAME_YEAR : OTHER_YEAR).format(at);
}

export function formatProtocol(proto: string | undefined): string {
  if (!proto) return "—";
  const p = proto.toLowerCase();
  if (p === "h1" || p === "h2" || p === "h3") return p.toUpperCase();
  return "—";
}

const STATE_LABELS: Partial<Record<string, string>> = {
  Running: "Downloading",
  Probing: "Connecting",
  Verifying: "Checking",
  Finalizing: "Finishing",
  AwaitingRefresh: "Needs a new link",
};

export function formatStateLabel(
  state: string,
  pauseReason?: string | null,
  errorCode?: string | null,
): string {
  if (state === "Paused" && pauseReason === "metered") return "Metered pause";
  if (state === "Queued" && errorCode) return "Trying again";
  return STATE_LABELS[state] ?? state;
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

/** Seconds from `90`, `1:30` or `1:02:03`; `null` for anything else. */
export function parseClock(text: string): number | null {
  const match = /^(?:(?:(\d+):)?(\d{1,2}):)?(\d+)$/.exec(text.trim());
  if (!match) return null;
  const [hours, minutes, seconds] = match.slice(1).map((part) => Number(part ?? 0));
  if (minutes !== undefined && match[2] !== undefined && (seconds ?? 0) > 59) return null;
  return (hours ?? 0) * 3600 + (minutes ?? 0) * 60 + (seconds ?? 0);
}

/** The full hour as people write it here, such as `23:00` or `11 PM`. */
export const formatHour = (hour: number): string =>
  new Date(2000, 0, 1, hour).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** The time of day, now. */
export const clockTime = (): string => new Date().toLocaleTimeString();
