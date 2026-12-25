import { afterEach, describe, expect, it } from "vitest";
import { readBackup, writeBackup, type Backup } from "./settingsBackup";
import { loadSoundPrefs, readSoundPrefs, saveSoundPrefs } from "./soundPrefs";
import type { RoutingRuleDto } from "./types";

afterEach(() => localStorage.clear());

const backup: Backup = {
  rules: [{ id: "r1", name: "ISOs" } as RoutingRuleDto],
  schedule: null,
  sound: { completionSound: true, quietHours: false },
  theme: "dark",
  density: "compact",
};

describe("settings backup", () => {
  it("reads what it wrote", () => {
    expect(readBackup(writeBackup(backup))).toEqual(backup);
  });

  it.each(["", "[]", "null", "{}", '{"schema":"another"}'])("refuses %j", (text) => {
    expect(() => readBackup(text)).toThrow(
      expect.objectContaining({ message: "This file is not a backup of Downdeck." }),
    );
  });

  it("drops values it does not know", () => {
    const file = JSON.parse(writeBackup(backup));
    file.ui = { theme: "pink", density: 7, completionSound: "yes" };
    file.rules = "none";
    expect(readBackup(JSON.stringify(file))).toEqual({
      rules: [],
      schedule: null,
      sound: { completionSound: false, quietHours: true },
    });
  });
});

describe("sound preferences", () => {
  it("are silent until they are switched on, and survive a broken store", () => {
    expect(loadSoundPrefs()).toEqual({ completionSound: false, quietHours: true });
    saveSoundPrefs({ completionSound: true, quietHours: false });
    expect(loadSoundPrefs()).toEqual({ completionSound: true, quietHours: false });
    localStorage.setItem("downdeck_ux_prefs_v1", "{");
    expect(loadSoundPrefs()).toEqual(readSoundPrefs(null));
  });
});
