import type { PaletteCommand } from "./components/shell/CommandPalette.svelte";
import type { Deck } from "./deck.svelte";
import type { Preferences } from "./preferences.svelte";
import { SECTIONS, type SettingsTarget } from "./settingsIndex";

export interface PaletteContext {
  deck: Deck;
  prefs: Preferences;
  openAdd: () => void;
  openSettings: (at: SettingsTarget) => void;
  openShortcuts: () => void;
  openStart: () => void;
  setSpeedLimit: (maxBps: number | null) => void;
  toggleBasket: () => void;
  toggleDetails: () => void;
}

const LIMITS_MB = [null, 50, 10, 2];
const THEMES = { system: "Follow the system", light: "Light", dark: "Dark" } as const;

/** What the command palette offers: actions first, then every setting. */
export function paletteCommands(ctx: PaletteContext): PaletteCommand[] {
  const { deck, prefs } = ctx;
  const actions: PaletteCommand[] = [
    {
      id: "add-url",
      label: "Add download",
      group: "Downloads",
      words: "url link new magnet torrent",
      shortcut: "Ctrl+N",
      run: ctx.openAdd,
    },
    {
      id: "pause-all",
      label: "Pause all",
      group: "Downloads",
      words: "stop",
      shortcut: "Ctrl+Shift+P",
      run: () => deck.pauseAll(),
    },
    {
      id: "resume-all",
      label: "Resume all",
      group: "Downloads",
      words: "start continue",
      shortcut: "Ctrl+Shift+R",
      run: () => deck.resumeAll(),
    },
    {
      id: "toggle-inspector",
      label: "Show or hide the details",
      group: "Window",
      words: "inspector panel",
      shortcut: "Ctrl+I",
      run: ctx.toggleDetails,
    },
    {
      id: "toggle-sidebar",
      label: "Make the sidebar narrow or wide",
      group: "Window",
      shortcut: "Ctrl+B",
      run: () => prefs.update({ sidebarCollapsed: !prefs.sidebarCollapsed }),
    },
    {
      id: "start-screen",
      label: "Show the start screen",
      group: "Window",
      words: "welcome first setup browser helpers connect",
      run: ctx.openStart,
    },
    {
      id: "toggle-basket",
      label: prefs.dropBasketEnabled ? "Hide the drop basket" : "Show the drop basket",
      group: "Window",
      words: "floating small",
      run: ctx.toggleBasket,
    },
    {
      id: "toggle-density",
      label: prefs.density === "compact" ? "Comfortable rows" : "Compact rows",
      group: "Window",
      words: "density height",
      run: () => prefs.toggleDensity(),
    },
    ...(Object.keys(THEMES) as (keyof typeof THEMES)[])
      .filter((theme) => theme !== prefs.theme)
      .map((theme) => ({
        id: `theme-${theme}`,
        label: `Theme: ${THEMES[theme]}`,
        group: "Window",
        words: "appearance colour color mode",
        run: () => prefs.update({ theme }),
      })),
    ...LIMITS_MB.map((mb) => ({
      id: mb === null ? "limit-unlimited" : `limit-${mb}mb`,
      label: mb === null ? "No speed limit" : `Limit the speed to ${mb} MB/s`,
      group: "Speed",
      words: "bandwidth throttle unlimited",
      run: () => ctx.setSpeedLimit(mb === null ? null : mb * 1_000_000),
    })),
    {
      id: "toggle-silent",
      label: prefs.silentMode ? "Turn silent mode off" : "Turn silent mode on",
      group: "Messages",
      words: "notifications quiet",
      run: () => prefs.update({ silentMode: !prefs.silentMode }),
    },
    {
      id: "open-settings",
      label: "Settings",
      group: "Help",
      words: "preferences options",
      shortcut: "Ctrl+,",
      run: () => ctx.openSettings("general"),
    },
    {
      id: "shortcuts",
      label: "Keyboard shortcuts",
      group: "Help",
      shortcut: "F1",
      run: ctx.openShortcuts,
    },
  ];
  const settings = SECTIONS.flatMap((section) =>
    section.items
      // It is an action above.
      .filter((item) => item.id !== "shortcuts")
      .map((item) => ({
        id: `set-${item.id}`,
        label: item.label,
        group: `Settings, ${section.label}`,
        words: item.words,
        run: () => ctx.openSettings(item.id),
      })),
  );
  return [...actions, ...settings];
}
