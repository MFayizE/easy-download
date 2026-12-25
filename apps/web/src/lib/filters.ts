import type { IconName } from "./brand/icons";
import type { StateFilter } from "./store.svelte";

/** The lists of the workspace, in the order of a download's life. */
export const FILTERS: readonly { id: StateFilter; label: string; icon: IconName }[] = [
  { id: "all", label: "All downloads", icon: "layers" },
  { id: "active", label: "Downloading", icon: "download" },
  { id: "queued", label: "Queued", icon: "clock" },
  { id: "paused", label: "Paused", icon: "pause" },
  { id: "completed", label: "Completed", icon: "check" },
  { id: "failed", label: "Failed", icon: "alert" },
];
