/** What the user can do with a download now. The daemon checks it again. */
import { fileIcon, isArchive, isTorrent } from "./fileKind";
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
export const canStartAgain = (r: Row): boolean =>
  (r.state === "Completed" || r.state === "Cancelled") &&
  /^(https?|s?ftps?|s3|hf|gh):/i.test(r.url);
export const canCancel = (r: Row): boolean => r.state !== "Completed" && r.state !== "Cancelled";
/** The file is where Downdeck knows it to be. */
export const canOpen = (r: Row): boolean =>
  r.state === "Completed" && (r.filePresence === "Present" || r.filePresence === "Relocated");
/** The site that a failed download needs a login for. The daemon names it in its message. */
export const loginSite = (r: Row & Pick<DownloadRow, "errorCode" | "errorMessage">) =>
  r.state === "Failed" && r.errorCode === "UNAUTHORIZED"
    ? /^(\S+) asks for a name/.exec(r.errorMessage ?? "")?.[1]
    : undefined;
/** A failed download can go on with a new link, too. */
export const canRefresh = (r: Row): boolean =>
  r.state === "AwaitingRefresh" ||
  (r.state === "Failed" && /^https?:/i.test(r.url) && !isTorrent(r));
export const canRelink = (r: Row): boolean =>
  r.state === "Completed" && (r.filePresence === "Missing" || r.filePresence === "Relocated");
/** The file is gone from the place where Downdeck left it. */
export const isMissing = (r: Row): boolean =>
  r.state === "Completed" && r.filePresence === "Missing";
/** At once, or as soon as the download is complete. */
export const canExtract = (r: Row & Pick<DownloadRow, "filename">): boolean =>
  isArchive(r.filename) &&
  !isTorrent(r) &&
  (canOpen(r) || (canCancel(r) && r.state !== "Failed"));
/** To another format, or to a part of it. */
export const canConvert = (r: Row & Pick<DownloadRow, "filename">): boolean =>
  canOpen(r) && ["video", "audio"].includes(fileIcon(r));
export const canQueue = (r: Row): boolean => canCancel(r) && r.state !== "AwaitingRefresh";
/** This only hides the action where a hand-off makes no sense. */
export const canHandOff = (r: Row): boolean => canCancel(r) && /^https?:/i.test(r.url) && !isTorrent(r);
