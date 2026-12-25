/** When the app may play its sound. Only this window needs it, so it stays in the page storage. */
export interface SoundPrefs {
  completionSound: boolean;
  /** No sound at night (see `chime.ts`). */
  quietHours: boolean;
}

const KEY = "downdeck_ux_prefs_v1";
const DEFAULTS: SoundPrefs = { completionSound: false, quietHours: true };

/** Reads what is there and replaces everything else by the default. */
export function readSoundPrefs(value: unknown): SoundPrefs {
  const from = (value ?? {}) as Partial<Record<keyof SoundPrefs, unknown>>;
  return {
    completionSound: from.completionSound === true,
    quietHours: from.quietHours !== false,
  };
}

export function loadSoundPrefs(): SoundPrefs {
  try {
    return readSoundPrefs(JSON.parse(localStorage.getItem(KEY) ?? "{}"));
  } catch {
    return DEFAULTS;
  }
}

export function saveSoundPrefs(next: SoundPrefs): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Without storage the choice is lost with the window.
  }
}
