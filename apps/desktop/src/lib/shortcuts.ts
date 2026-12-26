/** Every keyboard shortcut of the main window: the one list for the key handler and the `F1` sheet. */

export type ShortcutId =
  | "help"
  | "add"
  | "paste"
  | "search"
  | "palette"
  | "inspector"
  | "sidebar"
  | "settings"
  | "pause-all"
  | "resume-all";

interface Shortcut {
  keys: string;
  label: string;
  /** Handled by the main window. The others belong to the list of downloads. */
  id?: ShortcutId;
}

export const SHORTCUTS: readonly { group: string; items: readonly Shortcut[] }[] = [
  {
    group: "Anywhere",
    items: [
      { id: "add", keys: "Ctrl+N", label: "Add a download" },
      { id: "paste", keys: "Ctrl+V", label: "Add the link in the clipboard" },
      { id: "search", keys: "Ctrl+F", label: "Search the downloads" },
      { id: "palette", keys: "Ctrl+K", label: "Open the command palette" },
      { id: "pause-all", keys: "Ctrl+Shift+P", label: "Pause all downloads" },
      { id: "resume-all", keys: "Ctrl+Shift+R", label: "Resume all downloads" },
      { id: "inspector", keys: "Ctrl+I", label: "Show or hide the details" },
      { id: "sidebar", keys: "Ctrl+B", label: "Make the sidebar narrow or wide" },
      { id: "settings", keys: "Ctrl+,", label: "Open the settings" },
      { id: "help", keys: "F1 or ?", label: "Show this list" },
      { keys: "Esc", label: "Close a dialog, a menu or messages" },
    ],
  },
  {
    group: "In the list",
    items: [
      { keys: "↑ ↓ Home End PgUp PgDn", label: "Move" },
      { keys: "Shift+↑ ↓", label: "Select several rows" },
      { keys: "Ctrl+A", label: "Select all" },
      { keys: "Enter", label: "Open the file, or show the details of a download that is not complete" },
      { keys: "Space", label: "Pause or resume" },
      { keys: "Ctrl+C", label: "Copy the links" },
      { keys: "Alt+↑ ↓", label: "Move in the waiting line, in the view “Queued”" },
      { keys: "Shift+F10", label: "Open the menu of the row" },
      { keys: "Delete", label: "Remove from the list" },
      { keys: "Shift+Delete", label: "Delete the file too" },
    ],
  },
];

const BY_KEYS = new Map(
  SHORTCUTS.flatMap(({ items }) => items).flatMap(({ id, keys }) =>
    id ? keys.split(" or ").map((k) => [k.toLowerCase(), id] as const) : [],
  ),
);

/** Whether the key press goes into a text field. */
export function isTyping(target: EventTarget | null): boolean {
  const tag = (target as HTMLElement | null)?.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
}

export function shortcutOf(e: KeyboardEvent): ShortcutId | undefined {
  if (e.altKey || e.isComposing) return undefined;
  const mod = e.ctrlKey || e.metaKey;
  // "?" needs Shift on most keyboards, so only letters name that key.
  const shift = mod && e.shiftKey;
  const id = BY_KEYS.get(`${mod ? "ctrl+" : ""}${shift ? "shift+" : ""}${e.key.toLowerCase()}`);
  return (id === "paste" || e.key === "?") && isTyping(e.target) ? undefined : id;
}

const isMac = /mac/i.test(navigator.platform);

/** The keys as they are called on this system. */
export const keysHere = (keys: string): string => (isMac ? keys.replaceAll("Ctrl+", "⌘") : keys);
