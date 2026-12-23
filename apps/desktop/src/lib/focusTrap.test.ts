import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import DialogHost from "./__fixtures__/DialogHost.svelte";
import { openDialogs } from "./focusTrap";

const focused = () => document.activeElement;
const button = (name: string) => screen.getByRole("button", { name });

/** The browser moves the focus by itself; the trap only acts at the two ends. */
async function tab(shiftKey = false) {
  return fireEvent.keyDown(focused() ?? document.body, { key: "Tab", shiftKey });
}

describe("focusTrap (M8.2)", () => {
  beforeEach(async () => {
    render(DialogHost);
    button("Opener").focus();
    await fireEvent.click(button("Opener"));
  });
  afterEach(cleanup);

  it("starts at the wanted control and gives the focus back", async () => {
    expect(focused()).toBe(screen.getByLabelText("Name"));
    await fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(focused()).toBe(button("Opener"));
    expect(openDialogs()).toBe(0);
  });

  it("goes round with Tab and Shift+Tab, and skips a closed section", async () => {
    button("Next").focus();
    await tab();
    expect(focused()).toBe(button("Close"));
    await tab(true);
    expect(focused()).toBe(button("Next"));
    // Between the ends the browser decides.
    screen.getByLabelText("Name").focus();
    expect(await tab()).toBe(true);
  });

  it("pulls the focus back when it leaves the dialog", () => {
    button("Fallback").focus();
    expect(focused()).toBe(screen.getByLabelText("Name"));
  });

  it("closes only the dialog on top", async () => {
    await fireEvent.click(button("Next"));
    expect(openDialogs()).toBe(2);
    await fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.getByRole("dialog", { name: "First" })).toBeTruthy();
    expect(openDialogs()).toBe(1);
  });

  it("returns to the first opener when both dialogs close", async () => {
    button("Next").focus();
    await fireEvent.click(button("Next"));
    await fireEvent.click(button("Close both"));
    expect(openDialogs()).toBe(0);
    expect(focused()).toBe(button("Opener"));
  });

  it("uses the fallback when the opener is gone", async () => {
    button("Opener").remove();
    await fireEvent.keyDown(document.body, { key: "Escape" });
    expect(focused()).toBe(button("Fallback"));
  });
});
