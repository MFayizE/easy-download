import type { DownloadRow } from "./types";

export interface ErrorRecoveryHint {
  title: string;
  explanation: string;
  actionLabel?: string;
  actionKind?: "refresh" | "relink" | "resume" | "settings";
}

/**
 * Translates cryptic HTTP/OS download errors into plain-English explanations
 * and a single obvious recovery action for everyday users.
 */
export function describeRecovery(row: Pick<DownloadRow, "state" | "errorCode" | "errorMessage" | "filePresence">): ErrorRecoveryHint | null {
  if (row.filePresence === "Missing") {
    return {
      title: "File was moved or deleted",
      explanation: "Downdeck can no longer find this file in its saved folder. Point to its new location or download it again.",
      actionLabel: "Find on disk",
      actionKind: "relink",
    };
  }
  if (row.state === "AwaitingRefresh") {
    return {
      title: "Download link expired",
      explanation: "The website's temporary download link timed out. Grab a fresh link and Downdeck will resume right where it left off.",
      actionLabel: "Get fresh link",
      actionKind: "refresh",
    };
  }
  if (row.state !== "Failed") return null;

  const code = (row.errorCode ?? "").toLowerCase();
  const msg = (row.errorMessage ?? "").toLowerCase();

  if (code.includes("space") || msg.includes("enospc") || msg.includes("disk") || msg.includes("space")) {
    return {
      title: "Not enough free disk space",
      explanation: "Your download drive ran out of space. Free up space or pick another default folder in Settings, then retry.",
      actionLabel: "Open Settings",
      actionKind: "settings",
    };
  }
  if (msg.includes("403") || msg.includes("410") || msg.includes("expired") || msg.includes("forbidden")) {
    return {
      title: "Server refused or expired link",
      explanation: "This site requires a fresh download link or active login session.",
      actionLabel: "Get fresh link",
      actionKind: "refresh",
    };
  }
  if (msg.includes("429") || msg.includes("503") || msg.includes("rate") || msg.includes("too many")) {
    return {
      title: "Server asked us to slow down",
      explanation: "The server temporarily rate-limited requests. Wait a moment and retry cleanly.",
      actionLabel: "Retry now",
      actionKind: "resume",
    };
  }
  if (msg.includes("tls") || msg.includes("certificate") || msg.includes("dns") || msg.includes("connect")) {
    return {
      title: "Could not reach the server",
      explanation: "Check your internet connection, VPN, or proxy settings, then try resuming.",
      actionLabel: "Retry now",
      actionKind: "resume",
    };
  }
  return {
    title: "Download stopped unexpectedly",
    explanation: row.errorMessage?.trim() || "An unexpected error interrupted this transfer.",
    actionLabel: "Retry now",
    actionKind: "resume",
  };
}
