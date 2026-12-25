import { readSoundPrefs, type SoundPrefs } from "./soundPrefs";
import type { DensityPref, RoutingRuleDto, ScheduleConfigDto, ThemePref } from "./types";

const SCHEMA = "downdeck-backup-v1";
const THEMES: readonly ThemePref[] = ["system", "light", "dark"];
const DENSITIES: readonly DensityPref[] = ["default", "compact"];

/** What a backup holds. It never holds a password, a token or an API key. */
export interface Backup {
  rules: RoutingRuleDto[];
  schedule: ScheduleConfigDto | null;
  sound: SoundPrefs;
  theme?: ThemePref;
  density?: DensityPref;
}

export function writeBackup({ rules, schedule, sound, theme, density }: Backup): string {
  const file = {
    schema: SCHEMA,
    exportedAt: new Date().toISOString(),
    rules,
    schedule,
    ui: { ...sound, theme, density },
  };
  return JSON.stringify(file, null, 2);
}

/** Reads a backup. The daemon checks each rule and the schedule again when they are saved. */
export function readBackup(text: string): Backup {
  let file: Record<string, unknown> | null = null;
  try {
    file = JSON.parse(text) as Record<string, unknown> | null;
  } catch {
    // Said below.
  }
  if (file?.schema !== SCHEMA) throw { message: "This file is not a backup of Downdeck." };
  const ui = (file.ui ?? {}) as Record<string, unknown>;
  const theme = THEMES.find((t) => t === ui.theme);
  const density = DENSITIES.find((d) => d === ui.density);
  return {
    rules: Array.isArray(file.rules) ? (file.rules as RoutingRuleDto[]) : [],
    schedule: (file.schedule as ScheduleConfigDto | null | undefined) ?? null,
    sound: readSoundPrefs(ui),
    ...(theme && { theme }),
    ...(density && { density }),
  };
}
