import { api } from "./ipc";
import type { PaletteCommand } from "./components/CommandPalette.svelte";
import type { SettingsTab } from "./components/SettingsModal.svelte";
import type { Deck } from "./deck.svelte";
import type { Notices } from "./notices.svelte";
import type { Preferences } from "./preferences.svelte";

const LIMITS_MB = [null, 50, 10, 2];

export interface PaletteContext {
  deck: Deck;
  prefs: Preferences;
  notices: Notices;
  openAdd: () => void;
  openSettings: (tab: SettingsTab) => void;
  openShortcuts: () => void;
  toggleBasket: () => void;
  toggleInspector: () => void;
}

/** What the command palette offers. */
export function paletteCommands(ctx: PaletteContext): PaletteCommand[] {
  const { deck, prefs, notices } = ctx;
  const setLimit = async (mb: number | null) => {
    try {
      await api.updateSettings({ globalMaxBps: mb === null ? null : mb * 1_000_000 });
      notices.show(mb === null ? "Speed limit removed." : `Speed limit set to ${mb} MB/s.`, "ok");
    } catch {
      notices.show("The speed limit could not be changed.", "err");
    }
  };
  return [
    { id: "add-url", label: "Add download…", group: "Downloads", shortcut: "Ctrl+N", run: ctx.openAdd },
    {
      id: "pause-all",
      label: "Pause all",
      group: "Queue",
      shortcut: "Ctrl+Shift+P",
      run: () => deck.pauseAll(),
    },
    {
      id: "resume-all",
      label: "Resume all",
      group: "Queue",
      shortcut: "Ctrl+Shift+R",
      run: () => deck.resumeAll(),
    },
    ...LIMITS_MB.map((mb) => ({
      id: mb === null ? "limit-unlimited" : `limit-${mb}mb`,
      label: `Speed limit: ${mb === null ? "Unlimited" : `${mb} MB/s`}`,
      group: "Speed",
      run: () => setLimit(mb),
    })),
    {
      id: "toggle-silent",
      label: prefs.silentMode ? "Disable Silent Mode" : "Enable Silent Mode",
      group: "Notifications",
      run: () => prefs.update({ silentMode: !prefs.silentMode }),
    },
    {
      id: "toggle-basket",
      label: prefs.dropBasketEnabled ? "Hide Drop Basket" : "Show Drop Basket",
      group: "Window",
      run: ctx.toggleBasket,
    },
    {
      id: "toggle-inspector",
      label: prefs.drawerOpen ? "Close Inspector" : "Open Inspector",
      group: "View",
      shortcut: "Ctrl+I",
      run: ctx.toggleInspector,
    },
    {
      id: "cycle-theme",
      label: `Cycle theme (${prefs.theme})`,
      group: "View",
      run: () => prefs.cycleTheme(),
    },
    {
      id: "toggle-density",
      label: `Toggle density (${prefs.density})`,
      group: "View",
      run: () => prefs.toggleDensity(),
    },
    {
      id: "toggle-sidebar",
      label: "Toggle sidebar",
      group: "View",
      shortcut: "Ctrl+B",
      run: () => prefs.update({ sidebarCollapsed: !prefs.sidebarCollapsed }),
    },
    {
      id: "open-settings",
      label: "Open Settings",
      group: "Config",
      shortcut: "Ctrl+,",
      run: () => ctx.openSettings("general"),
    },
    {
      id: "open-rules",
      label: "Open Routing Rules",
      group: "Config",
      run: () => ctx.openSettings("rules"),
    },
    {
      id: "open-scheduler",
      label: "Open Scheduler & Throttling",
      group: "Config",
      run: () => ctx.openSettings("schedule"),
    },
    {
      id: "shortcuts",
      label: "Keyboard shortcuts",
      group: "Help",
      shortcut: "F1",
      run: ctx.openShortcuts,
    },
  ];
}
