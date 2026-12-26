import { formatBytes } from "./format";
import type { DownloadRow } from "./types";

type Row = Pick<DownloadRow, "state" | "totalBytes" | "torrent">;

/** The largest ratio that the daemon takes. */
export const UNTIL_STOPPED = 1000;

const WORK: Partial<Record<string, string>> = {
  looking_for_peers: "Looking for peers",
  fetching_details: "Fetching details",
};

/** What a torrent does, when it is something else than loading. */
export function torrentWork({ state, torrent }: Row): string | undefined {
  if (state === "Completed") return torrent?.activity === "sharing" ? "Sharing" : undefined;
  return state === "Running" || state === "Probing" ? WORK[torrent?.activity ?? ""] : undefined;
}

/** Others still get something from it, now or when it is complete. */
export const isShared = ({ torrent }: Row): boolean =>
  !!torrent && torrent.shareGoalBytes > torrent.uploadedBytes;

/** How many times its size goes to others. */
export const ratioOf = ({ torrent, totalBytes }: Row): number =>
  torrent && totalBytes ? Math.round((torrent.shareGoalBytes / totalBytes) * 100) / 100 : 0;

/** What others got, and when that ends. */
export function shareNote(row: Row): string {
  const { uploadedBytes = 0, shareGoalBytes = 0 } = row.torrent ?? {};
  if (!uploadedBytes && !shareGoalBytes) return "Nothing";
  const sent = formatBytes(uploadedBytes);
  if (!shareGoalBytes) return sent;
  return ratioOf(row) >= UNTIL_STOPPED
    ? `${sent}, until you stop it`
    : `${sent} of ${formatBytes(shareGoalBytes)}`;
}
