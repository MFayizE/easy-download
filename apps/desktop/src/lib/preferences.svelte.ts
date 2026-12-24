import { api } from "./ipc";
import {
  DEFAULT_COLUMN_PREFS,
  type ColumnPref,
  type DensityPref,
  type SortPref,
  type ThemePref,
  type UiPreferencesPatch,
  type UiPreferencesView,
} from "./types";

/** The view preferences of the main window. Rust stores them. */
export class Preferences {
  theme = $state<ThemePref>("system");
  density = $state<DensityPref>("default");
  sidebarCollapsed = $state(false);
  drawerOpen = $state(false);
  drawerHeight = $state(280);
  drawerDock = $state<"bottom" | "right">("bottom");
  dropBasketEnabled = $state(false);
  recentCommands = $state<string[]>([]);
  columns = $state<ColumnPref[]>(DEFAULT_COLUMN_PREFS.map((c) => ({ ...c })));
  sort = $state<SortPref>({ field: "createdAt", dir: "desc" });
  silentMode = $state(false);
  clipboardMonitor = $state(false);
  mediaPlayerPath = $state<string | null>(null);
  /** `true` until the stored value is known, so that nothing is offered too early. */
  meteredOfferSeen = $state(true);
  firstRunDismissed = $state(true);
  askWhereToSave = $state(true);

  load(stored: UiPreferencesView): void {
    const columns = stored.columns.length > 0 ? stored.columns : this.columns;
    Object.assign(this, {
      meteredOfferSeen: false,
      firstRunDismissed: false,
      ...stored,
      columns,
    });
  }

  /** Applies a change at once and stores it. */
  update(patch: UiPreferencesPatch): void {
    Object.assign(this, patch);
    void api.updateUiPreferences(patch).catch(() => {});
  }

  cycleTheme(): void {
    const next = { system: "light", light: "dark", dark: "system" } as const;
    this.update({ theme: next[this.theme] });
  }

  toggleDensity(): void {
    this.update({ density: this.density === "default" ? "compact" : "default" });
  }
}
