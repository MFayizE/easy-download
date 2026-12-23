import type { ConnectionState } from "./types";

/** A capture result that stays on the badge until something newer than a stream count clears it. */
export type BadgeMark = "ok" | "error" | null;

export interface BadgeInput {
  mark: BadgeMark;
  connection: ConnectionState;
  captureEnabled: boolean;
  /** Streams detected on the active tab. */
  streamCount: number;
  awaitingRefresh: number;
}

export interface BadgeView {
  text: string;
  color?: string;
}

/** Precedence: `!` > `✓` > stream count > `OFF` > downloads awaiting refresh > nothing. */
export function computeBadge(input: BadgeInput): BadgeView {
  if (
    input.mark === "error" ||
    input.connection === "host_missing" ||
    input.connection === "daemon_offline" ||
    input.connection === "update_required"
  ) {
    return { text: "!", color: "#b42318" };
  }
  if (input.mark === "ok") return { text: "✓", color: "#176b30" };
  if (input.streamCount > 0) return { text: String(input.streamCount), color: "#1d4ed8" };
  if (!input.captureEnabled) return { text: "OFF", color: "#4a5260" };
  if (input.awaitingRefresh > 0) return { text: String(input.awaitingRefresh), color: "#7a5000" };
  return { text: "" };
}
