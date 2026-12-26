import { api } from "./ipc";
import {
  DEFAULT_COLUMN_PREFS,
  type ColumnId,
  type ColumnPref,
  type DensityPref,
  type SortPref,
  type ThemePref,
  type UiPreferencesPatch,
  type UiPreferencesView,
} from "./types";

/**
 * The stored columns, with what this version added or took away. Until 2026-12 the progress had a
 * column of its own; it is part of the status now, which needs more room for it.
 */
function columnsNow(stored: readonly ColumnPref[]): ColumnPref[] {
  const older = stored.some((c) => (c.id as string) === "progress");
  const known = older
    ? []
    : stored.filter((c) => DEFAULT_COLUMN_PREFS.some((d) => d.id === c.id)).map((c) => ({ ...c }));
  const missing = DEFAULT_COLUMN_PREFS.filter((d) => !known.some((c) => c.id === d.id)).map((d) => ({
    ...d,
    // A column that the user had switched on stays on.
    visible: d.visible || (older && OPTIONAL.includes(d.id) && isOn(stored, d.id)),
  }));
  return [...known, ...missing];
}
/** These two were off before, so only the user can have switched them on. */
const OPTIONAL: readonly ColumnId[] = ["category", "destDir"];
const isOn = (stored: readonly ColumnPref[], id: ColumnId): boolean =>
  stored.some((c) => c.id === id && c.visible);

/** The view preferences of the main window. Rust stores them. */
export class Preferences {
  theme = $state<ThemePref>("system");
  density = $state<DensityPref>("default");
  sidebarCollapsed = $state(false);
  drawerOpen = $state(false);
  drawerHeight = $state(280);
  drawerDock = $state<"bottom" | "right">("right");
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
  showProgress = $state(true);
  welcomeSeen = $state(true);
  helpersWanted = $state.raw<string[]>([]);

  load(stored: UiPreferencesView): void {
    Object.assign(this, {
      meteredOfferSeen: false,
      firstRunDismissed: false,
      ...stored,
      columns: columnsNow(stored.columns),
      ...((stored.sort.field as string) === "progress" && {
        sort: { ...stored.sort, field: "state" },
      }),
    });
  }

  /** Applies a change at once and stores it. */
  update(patch: UiPreferencesPatch): void {
    Object.assign(this, patch);
    void api.updateUiPreferences(patch).catch(() => {});
  }

  toggleDensity(): void {
    this.update({ density: this.density === "default" ? "compact" : "default" });
  }
}
