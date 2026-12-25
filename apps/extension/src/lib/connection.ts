import type { IconName } from "./brand/icons";
import type { ConnectionState } from "./types";

export interface ConnectionInfo {
  icon: IconName;
  text: string;
  tone: "ok" | "warn" | "err" | "";
  /** What to do about it. */
  help?: string;
}

/** The words for the connection, the same in the popup and on the options page. */
export function describeConnection(state: ConnectionState | undefined, version?: string): ConnectionInfo {
  switch (state) {
    case "connected":
      return { icon: "check-circle", text: version ? `Connected v${version}` : "Connected", tone: "ok" };
    case "daemon_offline":
      return { icon: "pause-circle", text: "Not running", tone: "warn", help: "Downdeck is not running." };
    case "update_required":
      return {
        icon: "alert",
        text: "Update required",
        tone: "err",
        help: "Downdeck and this extension do not fit together. Update both.",
      };
    case "host_missing":
      return {
        icon: "alert",
        text: "Setup needed",
        tone: "err",
        help: "In the app, open Settings, then Browser and video, and connect this browser.",
      };
    default:
      return { icon: "refresh", text: "Checking…", tone: "" };
  }
}
