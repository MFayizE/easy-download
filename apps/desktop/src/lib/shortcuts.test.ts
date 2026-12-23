import { describe, expect, it } from "vitest";
import { shortcutOf } from "./shortcuts";

const press = (key: string, init: KeyboardEventInit = {}, tag = "div") => {
  const e = new KeyboardEvent("keydown", { key, ...init });
  Object.defineProperty(e, "target", { value: document.createElement(tag) });
  return shortcutOf(e);
};

describe("shortcuts (M8.2)", () => {
  it.each([
    ["F1", {}, "help"],
    ["?", { shiftKey: true }, "help"],
    ["n", { ctrlKey: true }, "add"],
    ["n", { metaKey: true }, "add"],
    [",", { ctrlKey: true }, "settings"],
    ["P", { ctrlKey: true, shiftKey: true }, "pause-all"],
    ["p", { ctrlKey: true }, undefined],
    ["n", {}, undefined],
    ["n", { ctrlKey: true, altKey: true }, undefined],
  ])("%s with %o is %s", (key, init, id) => {
    expect(press(key, init)).toBe(id);
  });

  it("leaves typing alone", () => {
    expect(press("?", { shiftKey: true }, "input")).toBeUndefined();
    expect(press("v", { ctrlKey: true }, "textarea")).toBeUndefined();
    expect(press("v", { ctrlKey: true })).toBe("paste");
    expect(press("F1", {}, "input")).toBe("help");
  });
});
