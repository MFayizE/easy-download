/** What the user can do with a download now. The daemon checks it again. */
import { isTorrent } from "./fileKind";
import type { DownloadRow, DownloadState } from "./types";

type Row = Pick<DownloadRow, "state" | "filePresence" | "url" | "category">;

const PAUSABLE: readonly DownloadState[] = [
  "Running",
  "Probing",
  "Verifying",
  "Finalizing",
  "Queued",
];

export const canPause = (r: Row): boolean => PAUSABLE.includes(r.state);
export const canResume = (r: Row): boolean => r.state === "Paused" || r.state === "Failed";
export const canCancel = (r: Row): boolean => r.state !== "Completed" && r.state !== "Cancelled";
/** The file is where Downdeck knows it to be. */
export const canOpen = (r: Row): boolean =>
  r.state === "Completed" && (r.filePresence === "Present" || r.filePresence === "Relocated");
/** A failed download can go on with a new link, too. */
export const canRefresh = (r: Row): boolean =>
  r.state === "AwaitingRefresh" ||
  (r.state === "Failed" && /^https?:/i.test(r.url) && !isTorrent(r));
export const canRelink = (r: Row): boolean =>
  r.state === "Completed" && (r.filePresence === "Missing" || r.filePresence === "Relocated");
/** The file is gone from the place where Downdeck left it. */
export const isMissing = (r: Row): boolean =>
  r.state === "Completed" && r.filePresence === "Missing";
/** This only hides the action where a hand-off makes no sense. */
export const canHandOff = (r: Row): boolean => canCancel(r) && /^https?:/i.test(r.url) && !isTorrent(r);
