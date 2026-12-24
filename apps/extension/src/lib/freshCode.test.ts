import { beforeEach, describe, expect, it, vi } from "vitest";
import { fakeBrowser } from "@webext-core/fake-browser";

vi.mock("wxt/browser", async () => ({ browser: (await import("@webext-core/fake-browser")).fakeBrowser }));

import { version } from "../../package.json";
import { reloadIfOutdated } from "./freshCode";

describe("an extension from a folder after an update of the application", () => {
  const reload = vi.fn();
  beforeEach(() => {
    fakeBrowser.reset();
    reload.mockReset();
    fakeBrowser.runtime.reload = reload;
    fakeBrowser.runtime.getManifest = () => ({ manifest_version: 3, name: "Downdeck", version });
  });

  it("does nothing while code and manifest belong together", async () => {
    expect(await reloadIfOutdated()).toBe(false);
    expect(reload).not.toHaveBeenCalled();
  });

  it("loads itself again once, and not for ever", async () => {
    expect(await reloadIfOutdated("0.0.1")).toBe(true);
    expect(await reloadIfOutdated("0.0.1")).toBe(false);
    expect(reload).toHaveBeenCalledTimes(1);
    expect(await reloadIfOutdated("0.0.2")).toBe(true);
  });
});
