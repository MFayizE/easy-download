import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api } from "./ipc";
import { NewVersion } from "./newVersion.svelte";

const HOUR = 3_600_000;
const NOW = 1_800_000_000_000;
const newer = { installed: "0.1.0", latest: "0.2.0", update_available: true, download_bytes: 0 };
let desktopVersion = "0.1.0";

beforeEach(() => {
  localStorage.clear();
  desktopVersion = "0.1.0";
  vi.spyOn(api, "getAppInfo").mockImplementation(async () => ({ desktopVersion }) as never);
});
afterEach(() => vi.restoreAllMocks());

it("looks once a day, also after a restart, and keeps what it found", async () => {
  const look = vi.spyOn(api, "checkSidecarUpdate").mockResolvedValue(newer);
  const first = new NewVersion();
  await first.lookIfDue(NOW);
  await first.lookIfDue(NOW + HOUR);
  expect(look.mock.calls).toEqual([["downdeck"]]);
  expect(first.shown).toBe("0.2.0");

  const second = new NewVersion();
  await second.lookIfDue(NOW + 23 * HOUR);
  expect(look).toHaveBeenCalledTimes(1);
  expect(second.shown).toBe("0.2.0");
  await second.lookIfDue(NOW + 24 * HOUR);
  expect(look).toHaveBeenCalledTimes(2);

  // The update is done.
  desktopVersion = "0.2.0";
  const third = new NewVersion();
  await third.lookIfDue(NOW + 25 * HOUR);
  expect(third.shown).toBeNull();
});

it("skips one version, and not the one after it", async () => {
  const look = vi.spyOn(api, "checkSidecarUpdate").mockResolvedValue(newer);
  const note = new NewVersion();
  await note.lookIfDue(NOW);
  note.skip();
  expect(note.shown).toBeNull();
  expect(new NewVersion().shown).toBeNull();
  look.mockResolvedValue({ ...newer, latest: "0.3.0" });
  await note.lookIfDue(NOW + 24 * HOUR);
  expect(note.shown).toBe("0.3.0");
});

it("asks nobody while it is off", async () => {
  const look = vi.spyOn(api, "checkSidecarUpdate").mockResolvedValue(newer);
  new NewVersion().setOn(false);
  const note = new NewVersion();
  await note.lookIfDue(NOW);
  expect(note.on).toBe(false);
  expect(look).not.toHaveBeenCalled();
});

it("tries again after an hour without an answer, and after a clock that was wrong", async () => {
  const look = vi.spyOn(api, "checkSidecarUpdate").mockRejectedValue({ message: "offline" });
  const note = new NewVersion();
  await note.lookIfDue(NOW);
  await note.lookIfDue(NOW + HOUR / 2);
  expect(look).toHaveBeenCalledTimes(1);
  await note.lookIfDue(NOW + HOUR);
  expect(look).toHaveBeenCalledTimes(2);
  await note.lookIfDue(NOW - 1000 * HOUR);
  expect(look).toHaveBeenCalledTimes(3);
});
