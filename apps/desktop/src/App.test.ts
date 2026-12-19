import { render, screen } from "@testing-library/svelte";
import { describe, expect, it } from "vitest";
import App from "./App.svelte";

describe("App shell", () => {
  it("renders the title and scaffold status", () => {
    render(App);
    expect(screen.getByRole("heading", { name: "EASY DOWNLOAD" })).toBeTruthy();
    expect(screen.getByTestId("status").textContent).toContain("Milestone 2.1");
  });

  it("accepts a custom title prop", () => {
    render(App, { props: { title: "Custom" } });
    expect(screen.getByRole("heading", { name: "Custom" })).toBeTruthy();
  });
});
