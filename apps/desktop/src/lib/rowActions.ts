import type { IconName } from "./brand/icons";
import type { MenuItem } from "./components/Menu.svelte";
import { isTorrent } from "./fileKind";
import {
  canCancel,
  canConvert,
  canExtract,
  canHandOff,
  canOpen,
  canPause,
  canQueue,
  canRefresh,
  canRelink,
  canResume,
  canStartAgain,
  loginSite,
} from "./rowState";
import { isShared } from "./torrents";
import type { DownloadRow, LinePlace, QueueDto } from "./types";

/** What the list, its menu and the toolbar can do. The main window provides it. */
export interface RowActions {
  inspect: (row: DownloadRow) => void;
  togglePause: (row: DownloadRow) => void;
  pause: (ids: string[]) => void;
  resume: (ids: string[]) => void;
  /** Loads complete or cancelled ones once more. */
  again: (ids: string[]) => void;
  open: (id: string) => void;
  reveal: (id: string) => void;
  refresh: (row: DownloadRow) => void;
  relink: (row: DownloadRow) => void;
  handOff: (rows: DownloadRow[]) => void;
  /** Asks for the password first. */
  extract: (rows: DownloadRow[]) => void;
  /** Ends an extraction or a conversion, or keeps an archive from being extracted later. */
  stopWork: (rows: DownloadRow[]) => void;
  convert: (row: DownloadRow) => void;
  moveToQueue: (rows: DownloadRow[]) => void;
  /** Moves them in the waiting line. One that is paused goes on. */
  arrange: (ids: string[], place: LinePlace) => void;
  /** Asks for the speed limit first. */
  limit: (rows: DownloadRow[]) => void;
  /** Asks first how much of these torrents goes to others. */
  share: (rows: DownloadRow[]) => void;
  stopSharing: (rows: DownloadRow[]) => void;
  /** Asks for the name and the password first. */
  signIn: (rows: DownloadRow[]) => void;
  copyUrls: (rows: DownloadRow[]) => void;
  cancel: (ids: string[]) => void;
  /** With `deleteFile` the user is asked first, and the files go to the recycle bin. */
  remove: (ids: string[], deleteFile: boolean) => void;
}

/** What is going on with the downloads. The deck knows it. */
export interface Work {
  /** What is done with complete files now, by download. */
  doing: ReadonlyMap<string, string>;
  /** Whether this archive is extracted when it is complete. */
  willExtract: (row: DownloadRow) => boolean;
  queues: readonly QueueDto[];
}

export type CommandId =
  | "open"
  | "reveal"
  | "extract"
  | "skip"
  | "convert"
  | "stop"
  | "signIn"
  | "resume"
  | "again"
  | "pause"
  | "queue"
  | "soonest"
  | "latest"
  | "limit"
  | "share"
  | "unshare"
  | "refresh"
  | "relink"
  | "handOff"
  | "inspect"
  | "copy"
  | "cancel"
  | "remove"
  | "delete";

export interface Command extends MenuItem {
  id: CommandId;
}

/** More windows than this at once would only be a mistake. */
const MAX_OPEN = 10;

/**
 * What can be done with these downloads now, for the menu of the list, the bar above it and the details.
 * `rows` are those of the selected `ids` that are in memory.
 */
export function commandsFor(
  rows: DownloadRow[],
  ids: string[],
  actions: RowActions,
  work: Work,
): Command[] {
  const several = ids.length > 1;
  const list: Command[] = [];
  /** The "#" in a label is the number of downloads, when several are selected. */
  const add = (
    id: CommandId,
    label: string,
    icon: IconName,
    which: DownloadRow[],
    run: (rows: DownloadRow[]) => void,
    first = false,
  ) => {
    if (which.length === 0) return;
    const count = several ? ` ${which.length}` : "";
    list.push({ id, label: label.replace("#", count), icon, first, run: () => run(which) });
  };
  const each = (run: (row: DownloadRow) => void) => (which: DownloadRow[]) => which.forEach(run);
  const byId = (run: (ids: string[]) => void) => (which: DownloadRow[]) =>
    run(which.map((r) => r.id));

  const one = several ? [] : rows;
  const busy = rows.filter((r) => work.doing.has(r.id));
  const idle = (r: DownloadRow) => !work.doing.has(r.id);
  const archives = rows.filter((r) => canExtract(r) && idle(r) && !work.willExtract(r));
  const later = archives.some((r) => !canOpen(r)) ? " when done" : "";
  const complete = rows.filter(canOpen);
  const openable = complete.length > MAX_OPEN ? [] : complete;
  const resumable = rows.filter(canResume);
  const metered = rows.every((r) => r.pauseReason === "metered");
  const resume = metered ? "Resume anyway" : one[0]?.state === "Failed" ? "Try again" : "Resume#";
  const queueable = work.queues.length > 0 ? rows.filter(canQueue) : [];
  const pausable = rows.filter(canPause);

  add("open", "Open#", "external", openable, each((r) => actions.open(r.id)));
  add("reveal", "Show in folder", "folder", openable, each((r) => actions.reveal(r.id)));
  add("extract", `Extract#${later}…`, "extract", archives, actions.extract);
  add("skip", "Do not extract#", "extract", rows.filter(work.willExtract), actions.stopWork);
  const media = one.filter((r) => canConvert(r) && idle(r));
  add("convert", "Convert or cut…", "video", media, each(actions.convert));
  add("stop", "Stop this work", "stop", busy, actions.stopWork);
  add("signIn", "Sign in…", "shield", rows.filter(loginSite), actions.signIn, true);
  add("resume", resume, "play", resumable, byId(actions.resume), true);
  add("pause", "Pause#", "pause", pausable, byId(actions.pause), resumable.length === 0);
  const ended = rows.every(canStartAgain) ? rows : [];
  add("again", "Download# again", "download", ended, byId(actions.again));
  const waiting = rows.filter((r) => r.state === "Queued");
  const arrange = (place: LinePlace) => byId((which) => actions.arrange(which, place));
  add("soonest", "Download# first", "chevron-up", [...waiting, ...resumable], arrange("first"));
  add("latest", "Download# last", "chevron-down", waiting, arrange("last"));
  add("limit", "Limit speed#…", "speed", rows.filter(canCancel), actions.limit);
  const torrents = rows.filter((r) => isTorrent(r) && r.state !== "Cancelled");
  const shared = torrents.filter((r) => r.state === "Completed" && isShared(r));
  add("unshare", "Stop sharing#", "stop", shared, actions.stopSharing, true);
  add("share", "Share# with others…", "torrent", torrents, actions.share);
  add("queue", "Move# to queue…", "layers", queueable, actions.moveToQueue);
  add("refresh", "New link…", "refresh", one.filter(canRefresh), each(actions.refresh));
  add("relink", "Locate file…", "link", one.filter(canRelink), each(actions.relink));
  const sendable = rows.filter(canHandOff);
  add("handOff", "Send# to another computer…", "server", sendable, actions.handOff);
  add("inspect", "Details", "info", one, each(actions.inspect));
  add("copy", several ? "Copy# URLs" : "Copy URL", "copy", rows, actions.copyUrls, true);
  const cancellable = rows.filter(canCancel);
  add("cancel", several ? "Cancel#" : "Cancel download", "ban", cancellable, byId(actions.cancel));
  const remove = (id: CommandId, label: string, deleteFile: boolean): Command => ({
    id,
    label,
    icon: "trash",
    danger: true,
    first: !deleteFile,
    run: () => actions.remove(ids, deleteFile),
  });
  return [
    ...list,
    remove("remove", "Remove from list", false),
    remove("delete", several ? `Delete ${ids.length} files…` : "Delete file…", true),
  ];
}
