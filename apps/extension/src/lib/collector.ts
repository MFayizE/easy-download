export const COLLECTOR_MAX_LINKS = 5_000;
export const COLLECTOR_MAX_URL_BYTES = 8_192;
export const COLLECTOR_MAX_TEXT_CHARS = 256;
export const CAPTURE_KEY_PREFIX = "downdeck_grab_";

export type CollectedTag = "a" | "area" | "source" | "video" | "audio" | "img";

export interface CollectedLink {
  url: string;
  text: string;
  tag: CollectedTag;
}

export interface CapturePayload {
  pageUrl: string;
  pageTitle: string;
  capturedAt: number;
  mode: "page" | "selection";
  truncated: boolean;
  links: CollectedLink[];
  /** Originating tab metadata attached by background worker for cookie-store resolution. */
  sourceTabId?: number;
  sourceCookieStoreId?: string;
}

export function makeSessionCaptureKey(): string {
  const bytes = new Uint8Array(12);
  crypto.getRandomValues(bytes);
  let hex = "";
  for (const b of bytes) {
    hex += b.toString(16).padStart(2, "0");
  }
  return `${CAPTURE_KEY_PREFIX}${hex}`;
}

export function isValidCaptureKey(key: string): boolean {
  return key.startsWith(CAPTURE_KEY_PREFIX) && /^[a-z0-9_]{12,64}$/.test(key);
}

/**
 * Self-contained static collector passed to `browser.scripting.executeScript`.
 * MUST NOT reference any outer module symbols or globals beyond standard DOM APIs.
 * Runs read-only in the isolated world under `activeTab`: zero DOM mutation, zero page globals.
 */
export function collectLinksFromDocument(mode: "page" | "selection"): CapturePayload {
  const MAX_LINKS = 5000;
  const MAX_URL_LEN = 8192;
  const MAX_TEXT_LEN = 256;

  const isAllowedUrl = (raw: string): boolean => {
    if (!raw || raw.length > MAX_URL_LEN) return false;
    for (let i = 0; i < raw.length; i++) {
      const code = raw.charCodeAt(i);
      if (code <= 0x20 || code === 0x7f) return false;
    }
    try {
      const parsed = new URL(raw);
      return (parsed.protocol === "http:" || parsed.protocol === "https:") && parsed.hostname.length > 0;
    } catch {
      return false;
    }
  };

  const clampText = (raw: string | null | undefined): string => {
    const clean = (raw ?? "").replace(/\s+/g, " ").trim();
    return clean.length > MAX_TEXT_LEN ? clean.slice(0, MAX_TEXT_LEN) : clean;
  };

  const selector = "a[href], area[href], source[src], video[src], audio[src], img[src]";
  const elements: Element[] = [];
  if (mode === "selection") {
    const sel = window.getSelection();
    if (sel && sel.rangeCount > 0) {
      const seen = new Set<Element>();
      for (let r = 0; r < sel.rangeCount; r++) {
        const range = sel.getRangeAt(r);
        const container = range.commonAncestorContainer;
        const root =
          container.nodeType === Node.ELEMENT_NODE
            ? (container as Element)
            : container.parentElement;
        if (!root) continue;
        if (root.matches(selector) && range.intersectsNode(root) && !seen.has(root)) {
          seen.add(root);
          elements.push(root);
        }
        const nodes = root.querySelectorAll(selector);
        for (let i = 0; i < nodes.length; i++) {
          const el = nodes[i];
          if (el && range.intersectsNode(el) && !seen.has(el)) {
            seen.add(el);
            elements.push(el);
          }
        }
      }
    }
  } else {
    const nodes = document.querySelectorAll(selector);
    for (let i = 0; i < nodes.length; i++) {
      const el = nodes[i];
      if (el) elements.push(el);
    }
  }

  const links: CollectedLink[] = [];
  let truncated = false;
  for (let i = 0; i < elements.length; i++) {
    if (links.length >= MAX_LINKS) {
      truncated = true;
      break;
    }
    const el = elements[i];
    if (!el) continue;
    const tagName = el.tagName.toLowerCase();
    if (
      tagName !== "a" &&
      tagName !== "area" &&
      tagName !== "source" &&
      tagName !== "video" &&
      tagName !== "audio" &&
      tagName !== "img"
    ) {
      continue;
    }
    const attrName = tagName === "a" || tagName === "area" ? "href" : "src";
    const rawAttr = el.getAttribute(attrName);
    if (!rawAttr) continue;
    let absUrl: string;
    try {
      absUrl = new URL(rawAttr, document.baseURI).href;
    } catch {
      continue;
    }
    if (!isAllowedUrl(absUrl)) continue;
    const textSource =
      tagName === "img"
        ? el.getAttribute("alt") || el.getAttribute("title") || ""
        : el.textContent || el.getAttribute("title") || el.getAttribute("aria-label") || "";
    links.push({
      url: absUrl,
      text: clampText(textSource),
      tag: tagName,
    });
  }

  return {
    pageUrl: isAllowedUrl(location.href) ? location.href : "",
    pageTitle: clampText(document.title),
    capturedAt: Date.now(),
    mode,
    truncated,
    links,
  };
}
