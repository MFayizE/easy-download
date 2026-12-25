// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CapturePayload } from "./collector";
import type { PageReader } from "./morePages";

const SITE = "https://a.test";
const KEY = "downdeck_grab_0123456789abcdef";

const { fake } = vi.hoisted(() => ({
  fake: {
    storage: { session: { get: vi.fn(), remove: vi.fn(async () => {}) } },
    permissions: { request: vi.fn(), contains: vi.fn(), remove: vi.fn(async () => true) },
    runtime: { sendMessage: vi.fn() },
    tabs: {
      create: vi.fn(),
      get: vi.fn(),
      remove: vi.fn(async () => {}),
      onUpdated: { addListener: vi.fn(), removeListener: vi.fn() },
      onRemoved: { addListener: vi.fn(), removeListener: vi.fn() },
    },
    scripting: { executeScript: vi.fn() },
  },
}));
vi.mock("wxt/browser", () => ({ browser: fake }));

import LinkGrabber from "../../entrypoints/linkgrabber/App.svelte";
import { readPages, siteAccess, tabReader } from "./morePages";

const capture = (pageUrl: string, urls: string[]): CapturePayload => ({
  pageUrl,
  pageTitle: "List",
  capturedAt: 1,
  mode: "page",
  truncated: false,
  links: urls.map((url) => ({ url, text: "", tag: "a" })),
});
/** A list of three pages with one file each. The website shows the last one for every number after it. */
const site = (url: string) => {
  const page = Math.min(3, Number(new URL(url).searchParams.get("page") ?? 1));
  return capture(url, [`${SITE}/file-${page}.zip`, `${SITE}/list?page=${page + 1}`, `${SITE}/#top`]);
};
const pages = (...numbers: number[]) => numbers.map((n) => `${SITE}/list?page=${n}`);
const reader = () => ({ read: vi.fn<PageReader["read"]>(async (url) => site(url)) });

describe("reading more pages of a list", () => {
  it("stops behind the end of the list", async () => {
    const read = reader();
    const seen: number[] = [];
    const known = [`${SITE}/file-1.zip`, `${SITE}/`];
    const found = await readPages(pages(2, 3, 4, 5, 6), known, new AbortController().signal, (at) => seen.push(at), read);
    expect(found.links.map((link) => link.url)).toEqual([`${SITE}/file-2.zip`, `${SITE}/file-3.zip`]);
    expect(found.pages).toBe(2);
    // The fourth page has nothing new, and the others are not asked for.
    expect(seen).toEqual([0, 1, 2]);
  });

  it("stops when the user wants that, and at a page that cannot be read", async () => {
    const stop = new AbortController();
    const read = reader();
    const found = await readPages(pages(2, 3), [], stop.signal, () => stop.abort(), read);
    expect(read.read).toHaveBeenCalledTimes(1);
    expect(found.pages).toBe(1);
    const broken = { read: vi.fn(async () => Promise.reject(new Error("no access"))) };
    expect(await readPages(pages(2, 3), [], new AbortController().signal, () => {}, broken)).toEqual({ links: [], pages: 0 });
    expect(broken.read).toHaveBeenCalledTimes(1);
  });

  it("never opens more than 50 pages", async () => {
    const read = { read: vi.fn(async (url: string) => capture(url, [`${url}.zip`.replace("list?page=", "")])) };
    await readPages(pages(...Array.from({ length: 80 }, (_, i) => i)), [], new AbortController().signal, () => {}, read);
    expect(read.read).toHaveBeenCalledTimes(50);
  });

  it("asks for one website only", () => {
    expect(siteAccess("https://a.test:8443/list?page=2")).toBe("https://a.test/*");
    expect(siteAccess("file:///c/list")).toBeNull();
  });

  it("closes the tab, also when the page cannot be read", async () => {
    fake.tabs.create.mockResolvedValue({ id: 7 });
    fake.tabs.get.mockResolvedValue({ status: "complete", url: SITE });
    fake.scripting.executeScript.mockRejectedValue(new Error("no access"));
    await expect(tabReader.read(SITE, new AbortController().signal)).rejects.toThrow("no access");
    expect(fake.tabs.create).toHaveBeenCalledWith({ url: SITE, active: false });
    expect(fake.tabs.remove).toHaveBeenCalledWith(7);
    expect(fake.tabs.onUpdated.removeListener).toHaveBeenCalled();
  });
});

describe("the link page", () => {
  beforeEach(() => {
    window.location.hash = KEY;
    const first = capture(`${SITE}/list`, [`${SITE}/file-1.zip`, ...pages(2, 3)]);
    fake.storage.session.get.mockResolvedValue({ [KEY]: first });
    fake.permissions.contains.mockResolvedValue(false);
    let open = "";
    fake.tabs.create.mockReset().mockImplementation(async ({ url }: { url: string }) => ((open = url), { id: 7 }));
    fake.scripting.executeScript.mockReset().mockImplementation(async () => [{ result: site(open) }]);
    fake.permissions.request.mockReset().mockResolvedValue(true);
    fake.permissions.remove.mockClear();
  });
  afterEach(cleanup);

  it("adds the links of the other pages, and gives the access back", async () => {
    render(LinkGrabber);
    await fireEvent.click(await screen.findByRole("button", { name: "Collect their links" }));
    expect(fake.permissions.request).toHaveBeenCalledWith({ origins: [`${SITE}/*`] });
    expect(await screen.findByText("Added 3 links from 2 more pages.")).toBeTruthy();
    expect(fake.tabs.create.mock.calls.map(([tab]) => tab.url)).toEqual(pages(2, 3));
    expect(screen.getByText("file-3.zip")).toBeTruthy();
    await waitFor(() => expect(fake.permissions.remove).toHaveBeenCalledWith({ origins: [`${SITE}/*`] }));
  });

  it("opens nothing without a click, and nothing when the person says no", async () => {
    render(LinkGrabber);
    const collect = await screen.findByRole("button", { name: "Collect their links" });
    expect(fake.tabs.create).not.toHaveBeenCalled();
    fake.permissions.request.mockResolvedValue(false);
    await fireEvent.click(collect);
    expect(await screen.findByText("Without the permission, the other pages are not read.")).toBeTruthy();
    expect(fake.tabs.create).not.toHaveBeenCalled();
  });
});
