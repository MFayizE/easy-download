import { formatSpeed } from "./format";
import type { DownloadDiagnostics, SlowAction } from "./types";

/** The cause in plain words. An unknown cause is called unknown. */
export function explainCause(found: DownloadDiagnostics): string {
  const limit = found.evidence.limit_bps;
  switch (found.cause) {
    case "user_speed_limit":
      return `Your speed limit of ${formatSpeed(limit)} holds it back.`;
    case "schedule_speed_limit":
      return limit === 0
        ? "Your schedule pauses downloads at this hour."
        : `Your schedule limits downloads to ${formatSpeed(limit)} at this hour.`;
    case "rtt_bufferbloat":
      return `Your connection became slow to respond, so the adaptive limit is ${formatSpeed(limit)} now.`;
    case "server_per_conn_cap":
      return "The server limits the speed of each connection.";
    case "server_throttling":
      return "The server asks for fewer requests and makes the download wait.";
    case "disk_backpressure":
      return "Your disk is slower than the connection.";
    case "metered_paused":
      return "It waits because the current connection is metered.";
    case "retries":
      return "The connection fails repeatedly and has to be retried.";
    case "low_peer_count":
      return "Few peers have this torrent now.";
    case "not_slow":
      return "Nothing in EASY DOWNLOAD holds it back; the network sets its speed.";
    default:
      return found.state === "Running"
        ? "Unknown: there is not enough evidence to name a cause."
        : "Unknown: the download is not transferring now.";
  }
}

/** The numbers behind the cause; only those that were measured. */
export function describeEvidence({ evidence: e }: DownloadDiagnostics): string[] {
  const parts: string[] = [];
  const add = (value: number | undefined, text: (v: number) => string) => {
    if (value !== undefined) parts.push(text(value));
  };
  add(e.speed_bps, (v) => (v > 0 ? formatSpeed(v) : "0 KB/s"));
  if (e.connections !== undefined && e.max_connections !== undefined) {
    parts.push(`${e.connections} of ${e.max_connections} connections`);
  }
  add(e.bps_per_connection, (v) => `${formatSpeed(v)} for each connection`);
  add(e.network_wait_pct || undefined, (v) => `${v}% waiting for the network`);
  add(e.limit_wait_pct || undefined, (v) => `${v}% waiting for the speed limit`);
  add(e.disk_wait_pct || undefined, (v) => `${v}% waiting for the disk`);
  if (e.latency_ms !== undefined && e.best_latency_ms !== undefined) {
    parts.push(`response time ${e.latency_ms} ms (best ${e.best_latency_ms} ms)`);
  }
  add(e.http_status, (v) => `HTTP ${v}`);
  add(e.retry_in_secs, (v) => `next attempt in ${v} s`);
  add(e.retries, (v) => `${v} ${v === 1 ? "retry" : "retries"}`);
  add(e.peers, (v) => `${v} ${v === 1 ? "peer" : "peers"}`);
  return parts;
}

/** What the user can do: a button, or a sentence when there is nothing to press. */
export const ACTIONS: Record<SlowAction, { button: string } | { advice: string }> = {
  change_speed_limit: { button: "Change speed limit" },
  change_schedule: { button: "Change schedule" },
  resume_anyway: { button: "Resume anyway" },
  wait_for_server: { advice: "Wait: the download continues by itself." },
  use_faster_disk: { advice: "For the next download, choose a folder on a faster disk." },
};
