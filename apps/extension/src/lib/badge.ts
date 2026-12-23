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
    return { text: "!", color: "#bd2f25" };
  }
  if (input.mark === "ok") return { text: "✓", color: "#0f7050" };
  if (input.streamCount > 0) return { text: String(input.streamCount), color: "#1f5fd1" };
  if (!input.captureEnabled) return { text: "OFF", color: "#33415c" };
  if (input.awaitingRefresh > 0) return { text: String(input.awaitingRefresh), color: "#945700" };
  return { text: "" };
}
