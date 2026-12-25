import type { IconName } from "./brand/icons";
import type { DownloadState, QueueFilter } from "./types";

interface FilterDef {
  id: QueueFilter;
  /** The entry in the sidebar and the title of the list. */
  label: string;
  icon: IconName;
  /** The states that it stands for; none means all of them. */
  states: readonly DownloadState[];
  /** Shown only while there is something in it. */
  rare?: boolean;
}

/** The views of the list, by the state of a download. */
export const FILTERS: readonly FilterDef[] = [
  { id: "All", label: "All downloads", icon: "layers", states: [] },
  {
    id: "Active",
    label: "Downloading",
    icon: "download",
    states: ["Running", "Probing", "Verifying", "Finalizing"],
  },
  { id: "Queued", label: "Queued", icon: "clock", states: ["Queued"] },
  { id: "Paused", label: "Paused", icon: "pause", states: ["Paused"] },
  { id: "Completed", label: "Completed", icon: "check", states: ["Completed"] },
  { id: "Failed", label: "Failed", icon: "alert", states: ["Failed"] },
  {
    id: "AwaitingRefresh",
    label: "Needs a new link",
    icon: "refresh",
    states: ["AwaitingRefresh"],
    rare: true,
  },
  { id: "Cancelled", label: "Cancelled", icon: "ban", states: ["Cancelled"], rare: true },
];

export const filterOf = (id: QueueFilter): FilterDef =>
  FILTERS.find((f) => f.id === id) ?? (FILTERS[0] as FilterDef);

export type AddedSince = "any" | "today" | "week" | "month";

export const ADDED_SINCE: readonly { id: AddedSince; label: string }[] = [
  { id: "any", label: "Any time" },
  { id: "today", label: "Today" },
  { id: "week", label: "Last 7 days" },
  { id: "month", label: "Last 30 days" },
];

const DAYS_BACK: Record<AddedSince, number | null> = { any: null, today: 0, week: 6, month: 29 };

/** The first moment that counts: midnight, today or some days ago. */
export function addedAfter(since: AddedSince, now = new Date()): number | undefined {
  const days = DAYS_BACK[since];
  if (days === null) return undefined;
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() - days).getTime();
}

const MIB = 1024 * 1024;
export const MIN_SIZES: readonly { bytes: number; label: string }[] = [
  { bytes: 0, label: "Any size" },
  { bytes: 100 * MIB, label: "Over 100 MB" },
  { bytes: 1024 * MIB, label: "Over 1 GB" },
];
