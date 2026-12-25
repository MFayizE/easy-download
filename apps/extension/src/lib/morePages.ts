import { browser } from "wxt/browser";
import { parseHttpUrl } from "./classify";
import { collectLinksFromDocument, type CapturePayload, type CollectedLink } from "./collector";
import { isListPage, normalizeDedupKey } from "./linkgrabber";

/** A page that takes longer than this is read as far as it is. */
const LOAD_MS = 20_000;
export const MAX_PAGES = 50;
/** From all pages together. */
const MAX_LINKS = 20_000;

/** How the other pages of a list are read. The tests replace it. */
export interface PageReader {
  read(url: string, signal: AbortSignal): Promise<CapturePayload | undefined>;
}

export interface PagesResult {
  links: CollectedLink[];
  /** How many pages had something new. */
  pages: number;
}

/** The access to one website, as the browser asks for it. */
export function siteAccess(url: string): string | null {
  const page = parseHttpUrl(url);
  return page && `${page.protocol}//${page.hostname}/*`;
}

function whenLoaded(tabId: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const done = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      browser.tabs.onUpdated.removeListener(changed);
      browser.tabs.onRemoved.removeListener(removed);
      resolve();
    };
    const changed = (id: number, { status }: { status?: string }) => {
      if (id === tabId && status === "complete") done();
    };
    const removed = (id: number) => {
      if (id === tabId) done();
    };
    const timer = setTimeout(done, LOAD_MS);
    signal.addEventListener("abort", done);
    browser.tabs.onUpdated.addListener(changed);
    browser.tabs.onRemoved.addListener(removed);
    // It can be complete already.
    void browser.tabs.get(tabId).then(
      (tab) => tab.status === "complete" && tab.url !== "about:blank" && done(),
      done,
    );
  });
}

/**
 * Opens the page in a tab in the background, reads its links and closes the tab. The extension itself
 * loads nothing from the network, and the page is the one that the user would see.
 */
export const tabReader: PageReader = {
  async read(url, signal) {
    const tab = await browser.tabs.create({ url, active: false });
    if (tab.id === undefined) return undefined;
    try {
      await whenLoaded(tab.id, signal);
      if (signal.aborted) return undefined;
      const [found] = await browser.scripting.executeScript({
        target: { tabId: tab.id },
        func: collectLinksFromDocument,
        args: ["page"],
      });
      return found?.result ?? undefined;
    } finally {
      await browser.tabs.remove(tab.id).catch(() => {});
    }
  },
};

/**
 * Reads these pages one after the other. `known` are the links that are there already. A page without a
 * new link is behind the end of the list, and so is one that cannot be read: it stops there.
 */
export async function readPages(
  urls: readonly string[],
  known: readonly string[],
  signal: AbortSignal,
  onPage: (index: number) => void,
  reader: PageReader = tabReader,
): Promise<PagesResult> {
  const seen = new Set(known.map(normalizeDedupKey));
  const result: PagesResult = { links: [], pages: 0 };
  for (const [at, url] of urls.slice(0, MAX_PAGES).entries()) {
    if (signal.aborted || result.links.length >= MAX_LINKS) break;
    onPage(at);
    const page = await reader.read(url, signal).catch(() => undefined);
    const fresh = (page?.links ?? []).filter(({ url: link }) => {
      const key = normalizeDedupKey(link);
      if (key === null || seen.has(key) || isListPage(link)) return false;
      seen.add(key);
      return true;
    });
    if (fresh.length === 0) break;
    result.links.push(...fresh);
    result.pages += 1;
  }
  return result;
}
