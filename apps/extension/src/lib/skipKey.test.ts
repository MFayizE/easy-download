import { afterEach, expect, it, vi } from "vitest";

const sendMessage = vi.hoisted(() => vi.fn(async () => undefined));
vi.mock("wxt/browser", () => ({ browser: { runtime: { id: "ext", sendMessage } } }));

import script from "../../entrypoints/skip-key";
import { SkipNext } from "./skipKey";

afterEach(() => vi.unstubAllGlobals());

it("tells the background page about a real click with Alt, once", () => {
  const heard: Array<(event: object) => void> = [];
  vi.stubGlobal("window", { addEventListener: (_: string, listener: (event: object) => void) => heard.push(listener) });
  void script.main();
  void script.main();
  expect(heard).toHaveLength(1);
  const click = heard[0]!;
  click({ isTrusted: true, altKey: false });
  // The page made this one.
  click({ isTrusted: false, altKey: true });
  expect(sendMessage).not.toHaveBeenCalled();
  click({ isTrusted: true, altKey: true });
  expect(sendMessage.mock.calls).toEqual([[{ type: "skip_next" }]]);
});

it("lets one download pass, for a while", () => {
  const skip = new SkipNext();
  expect(skip.take(0)).toBe(false);
  skip.arm(1_000);
  expect(skip.take(10_000)).toBe(true);
  expect(skip.take(10_001)).toBe(false);
  skip.arm(1_000);
  expect(skip.take(16_000)).toBe(false);
});
