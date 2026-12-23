import type { DownloadRow } from "./types";

/** What the list, its menu and the toolbar can do. The main window provides it. */
export interface RowActions {
  inspect: (row: DownloadRow) => void;
  togglePause: (row: DownloadRow) => void;
  pause: (ids: string[]) => void;
  resume: (ids: string[]) => void;
  open: (id: string) => void;
  reveal: (id: string) => void;
  refresh: (row: DownloadRow) => void;
  relink: (row: DownloadRow) => void;
  handOff: (rows: DownloadRow[]) => void;
  copyUrls: (rows: DownloadRow[]) => void;
  cancel: (ids: string[]) => void;
  /** With `deleteFile` the user is asked first. */
  remove: (ids: string[], deleteFile: boolean) => void;
}
