// @vitest-environment jsdom
import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import {
  dedupLinks,
  expandSequence,
  filterLinksFast,
  filterLinksSlice,
  LINKGRABBER_MAX_SEQUENCE,
  normalizeDedupKey,
  parseExtensionList,
  sendLinkGrabberBatches,
} from "./linkgrabber";
import { readConsentedHeaders, resolveStoreId, type CredentialApi } from "./credentials";
import { NativeClientError } from "./nativePort";
import {
  armRefreshState,
  executeSmartRefresh,
  isArmedRefreshActive,
  matchesArmedDownload,
  REFRESH_ARM_TTL_MS,
  validateRefreshReferrer,
} from "./smartRefresh";
import type { CapturePayload } from "./collector";

const { storageSessionGet, storageSessionRemove, sendMessage } = vi.hoisted(() => ({
  storageSessionGet: vi.fn(),
  storageSessionRemove: vi.fn(async () => {}),
  sendMessage: vi.fn(),
}));

vi.mock("wxt/browser", () => ({
  browser: {
    runtime: {
      sendMessage,
    },
    storage: {
      session: {
        get: storageSessionGet,
        remove: storageSessionRemove,
      },
    },
    permissions: {
      request: vi.fn(async () => false),
    },
  },
}));

import LinkGrabberApp from "../../entrypoints/linkgrabber/App.svelte";

describe("LinkGrabber pure logic (Task 5.2)", () => {
  it("deduplicates URLs ignoring scheme/host case, default ports, and #fragment", () => {
    expect(normalizeDedupKey("HTTPS://Example.COM:443/files/a.zip#top")).toBe(
      "https://example.com/files/a.zip",
    );
    expect(normalizeDedupKey("http://example.com:80/files/a.zip#sec")).toBe(
      "http://example.com/files/a.zip",
    );
    const items = dedupLinks([
      { url: "https://cdn.example.com/a.zip#1", text: "One", tag: "a" },
      { url: "HTTPS://CDN.EXAMPLE.COM:443/a.zip#2", text: "Dup", tag: "a" },
      { url: "javascript:alert(1)", text: "Bad", tag: "a" },
      { url: "https://cdn.example.com/b.iso", text: "ISO", tag: "a" },
    ]);
    expect(items).toHaveLength(2);
    expect(items[0]?.preset).toBe("archives");
    expect(items[1]?.preset).toBe("programs");
  });

  it("filters by presets, include/exclude extensions, and text search", () => {
    const items = dedupLinks([
      { url: "https://example.com/a.zip", text: "archive", tag: "a" },
      { url: "https://example.com/b.pdf", text: "manual", tag: "a" },
      { url: "https://example.com/c.mp4", text: "video clip", tag: "video" },
      { url: "https://example.com/d.png", text: "logo", tag: "img" },
    ]);
    expect(
      filterLinksFast(items, {
        preset: "media",
        search: "",
        includeExts: [],
        excludeExts: [],
      }),
    ).toHaveLength(1);
    expect(
      filterLinksFast(items, {
        preset: "all",
        search: "",
        includeExts: parseExtensionList(".zip, pdf"),
        excludeExts: ["pdf"],
      }).map((i) => i.filename),
    ).toEqual(["a.zip"]);
    expect(
      filterLinksFast(items, {
        preset: "all",
        search: "manual",
        includeExts: [],
        excludeExts: [],
      }).map((i) => i.filename),
    ).toEqual(["b.pdf"]);
  });

  it("enforces time-sliced regex abort cap and length cap", async () => {
    const items = dedupLinks(
      Array.from({ length: 600 }, (_, i) => ({
        url: `https://example.com/file_${i}.zip`,
        text: `File ${i}`,
        tag: "a" as const,
      })),
    );
    let clock = 0;
    const abortedRes = await filterLinksSlice(items, {
      preset: "all",
      search: "",
      includeExts: [],
      excludeExts: [],
      regexPattern: "file_\\d+",
      totalCapMs: 50,
      nowMs: () => {
        clock += 20;
        return clock;
      },
      yieldSlice: async () => {},
    });
    expect(abortedRes.aborted).toBe(true);

    const overLen = await filterLinksSlice(items, {
      preset: "all",
      search: "",
      includeExts: [],
      excludeExts: [],
      regexPattern: "a".repeat(300),
    });
    expect(overLen.truncatedPattern).toBe(true);

    const invalid = await filterLinksSlice(items, {
      preset: "all",
      search: "",
      includeExts: [],
      excludeExts: [],
      regexPattern: "[unclosed",
    });
    expect(invalid.invalidRegex).toBe(true);
    expect(invalid.items).toHaveLength(0);
  });

  it("expands valid numeric sequences and refuses > 5,000 or host-crossing ranges", () => {
    const ok = expandSequence("https://cdn.example.com/part_[001-005].zip");
    expect(ok.ok).toBe(true);
    expect(ok.urls).toEqual([
      "https://cdn.example.com/part_001.zip",
      "https://cdn.example.com/part_002.zip",
      "https://cdn.example.com/part_003.zip",
      "https://cdn.example.com/part_004.zip",
      "https://cdn.example.com/part_005.zip",
    ]);
    const capOk = expandSequence(`https://cdn.example.com/f_[1-${LINKGRABBER_MAX_SEQUENCE}].bin`);
    expect(capOk.ok).toBe(true);
    expect(capOk.urls).toHaveLength(LINKGRABBER_MAX_SEQUENCE);

    expect(expandSequence("https://cdn.example.com/part_[001-9999].zip").ok).toBe(false);
    expect(expandSequence("https://host[1-3].example.com/a.zip").ok).toBe(false);
    expect(expandSequence("ftp://cdn.example.com/a_[1-3].zip").ok).toBe(false);
    expect(expandSequence("https://cdn.example.com/a_[5-1].zip").ok).toBe(false);
  });

  it("handles 20,000-link stress filtering cleanly and chunks sends <= 200 items/frame", async () => {
    const raw = Array.from({ length: 20_000 }, (_, i) => ({
      url: `https://cdn.example.com/assets/item_${i}.${i % 2 === 0 ? "zip" : "png"}`,
      text: `Asset ${i}`,
      tag: "a" as const,
    }));
    const deduped = dedupLinks(raw);
    expect(deduped).toHaveLength(20_000);
    const t0 = performance.now();
    const filtered = filterLinksFast(deduped, {
      preset: "archives",
      search: "item_19",
      includeExts: [],
      excludeExts: [],
    });
    const elapsed = performance.now() - t0;
    expect(filtered.length).toBeGreaterThan(0);
    expect(elapsed).toBeLessThan(1_000);

    // Chunked send verification (450 items => 3 frames: 200, 200, 50)
    const frames: number[] = [];
    const summary = await sendLinkGrabberBatches(
      deduped.slice(0, 450),
      { startPaused: true, includeCookies: false },
      {
        request: async (_op, payload) => {
          const list = payload.items as unknown[];
          frames.push(list.length);
          expect(payload.source).toBe("linkgrabber");
          expect(payload.start_paused).toBe(true);
          return {
            v: 1,
            rid: 1,
            ok: true,
            accepted: list.map((_, idx) => ({ id: `id-${idx}`, state: "Paused" })),
            rejected: [],
            dropped_headers: 0,
          };
        },
      },
    );
    expect(frames).toEqual([200, 200, 50]);
    expect(summary.accepted).toBe(450);
    expect(summary.rejected).toHaveLength(0);
  });

  it("renders hostile HTML strings strictly as inert text and deletes one-time session key", async () => {
    const payload: CapturePayload = {
      pageUrl: "https://example.com/files",
      pageTitle: "<img src=x onerror=alert(1)>",
      capturedAt: Date.now(),
      mode: "page",
      truncated: false,
      links: [
        {
          url: "https://example.com/archive.zip",
          text: "<script>alert(1)</script>Download",
          tag: "a",
        },
      ],
    };
    const key = "downdeck_grab_0123456789abcdef01234567";
    window.location.hash = `#${key}`;
    storageSessionGet.mockResolvedValueOnce({ [key]: payload });
    sendMessage.mockResolvedValueOnce({ total: 1, accepted: 1, rejected: [], droppedHeaders: 0 });

    const { container } = render(LinkGrabberApp);
    expect(await screen.findByText("archive.zip")).toBeTruthy();
    expect(storageSessionRemove).toHaveBeenCalledWith(key);
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("header svg")).toBeTruthy();
    expect(container.textContent).toContain("1 shown");
    expect(container.textContent).not.toMatch(/\d ms|[▾▸]/u);
    expect(container.textContent).toContain("<script>alert(1)</script>Download");

    // Select & send via UI
    await fireEvent.click(screen.getByRole("button", { name: /select all shown/i }));
    await fireEvent.click(screen.getByRole("button", { name: /send selected \(1\)/i }));
    expect(await screen.findByText(/1 accepted/)).toBeTruthy();
  });
});

describe("Smart Refresh pure logic (Task 5.3)", () => {
  it("validates referrer strictly (P6: rejects javascript:, file:, data:, chrome:)", () => {
    expect(validateRefreshReferrer("javascript:alert(1)")).toBeNull();
    expect(validateRefreshReferrer("file:///etc/passwd")).toBeNull();
    expect(validateRefreshReferrer("data:text/html,hi")).toBeNull();
    expect(validateRefreshReferrer("chrome://settings")).toBeNull();
    expect(validateRefreshReferrer("moz-extension://abc/page.html")).toBeNull();
    expect(validateRefreshReferrer("https://example.com/page?id=1")).toBe(
      "https://example.com/page?id=1",
    );
  });

  it("respects 5-minute arm TTL and matches filenames case-insensitively ignoring query", () => {
    const armed = armRefreshState(
      {
        id: "0190a3f2-7b1c-7d2e-9a4b-000000000001",
        filename: "Ubuntu-24.04.iso",
        host: "cdn.example.com",
        referrer: "javascript:bad()",
      },
      true,
      1_000,
    );
    expect(armed.referrer).toBeUndefined();
    expect(isArmedRefreshActive(armed, 1_000 + REFRESH_ARM_TTL_MS - 1)).toBe(true);
    expect(isArmedRefreshActive(armed, 1_000 + REFRESH_ARM_TTL_MS)).toBe(false);
    expect(
      matchesArmedDownload(armed, {
        id: 7,
        url: "https://mirror.example.com/ubuntu-24.04.iso?token=fresh",
      }),
    ).toBe(true);
    expect(
      matchesArmedDownload(armed, {
        id: 8,
        url: "https://mirror.example.com/other.iso",
      }),
    ).toBe(false);
  });

  it("commits on verified refresh and preserves browser download on 409 mismatch", async () => {
    const armed = armRefreshState(
      { id: "0190a3f2-7b1c-7d2e-9a4b-000000000001", filename: "big.bin", host: "cdn.example.com" },
      false,
    );
    const cancel = vi.fn(async () => {});
    const erase = vi.fn(async () => {});

    const daemonMismatch = await executeSmartRefresh(
      armed,
      { id: 100, url: "https://cdn.example.com/big.bin?t=wrong2" },
      {
        request: async () => {
          throw new NativeClientError(
            "daemon_error",
            "conflict",
            undefined,
            "RefreshIdentityMismatch",
          );
        },
        cancelBrowserDownload: cancel,
        eraseBrowserDownload: erase,
      },
    );
    expect(daemonMismatch.outcome).toBe("mismatch");
    expect(daemonMismatch.browserCopyKept).toBe(true);
    expect(cancel).not.toHaveBeenCalled();

    const mismatch = await executeSmartRefresh(
      armed,
      { id: 99, url: "https://cdn.example.com/big.bin?t=wrong" },
      {
        request: async () => {
          throw new NativeClientError("refresh_identity_mismatch", "mismatch", 409);
        },
        cancelBrowserDownload: cancel,
        eraseBrowserDownload: erase,
      },
    );
    expect(mismatch.outcome).toBe("mismatch");
    expect(mismatch.browserCopyKept).toBe(true);
    expect(mismatch.message).toBe("That file is not the one that expired.");
    expect(cancel).not.toHaveBeenCalled();
    expect(erase).not.toHaveBeenCalled();

    const ok = await executeSmartRefresh(
      armed,
      { id: 100, url: "https://cdn.example.com/big.bin?t=good" },
      {
        request: async () => ({ v: 1, rid: 1, ok: true, verified_by: "block0_blake3" }),
        cancelBrowserDownload: cancel,
        eraseBrowserDownload: erase,
      },
    );
    expect(ok.outcome).toBe("refreshed");
    expect(ok.verifiedBy).toBe("block0_blake3");
    expect(ok.browserCopyKept).toBe(false);
    expect(cancel).toHaveBeenCalledWith(100);
    expect(erase).toHaveBeenCalledWith(100);
  });
});

describe("Cookie-store resolution for LinkGrabber & Smart Refresh (Part A fix)", () => {
  const makeApi = (
    stores: Array<{ id: string; tabIds: number[] }>,
    permitted = true,
  ): CredentialApi => ({
    hasCookiesPermission: vi.fn(async () => permitted),
    getAllCookieStores: vi.fn(async () => stores),
    getAllCookies: vi.fn(async ({ storeId }) =>
      storeId === "0" || storeId === "firefox-default"
        ? [{ name: "sid", value: "tok123" }]
        : [{ name: "priv", value: "never" }],
    ),
  });

  it("falls back strictly to default non-incognito store when forceCookieConsent=true and tabId=-1", async () => {
    const chromeApi = makeApi([
      { id: "0", tabIds: [1] },
      { id: "1", tabIds: [2] },
    ]);
    const ffApi = makeApi([
      { id: "firefox-default", tabIds: [1] },
      { id: "firefox-private", tabIds: [2] },
    ]);

    // LinkGrabber (`tabId = -1`, explicit per-action consent) resolves `"0"` / `"firefox-default"`.
    const lgChrome = await readConsentedHeaders(
      "https://cdn.example.com/file.zip",
      "cdn.example.com",
      {},
      -1,
      { trustedHosts: [] },
      chromeApi,
      true,
    );
    expect(lgChrome.consent.cookies).toBe(true);
    expect(lgChrome.headers?.Cookie).toBe("sid=tok123");

    const lgFf = await readConsentedHeaders(
      "https://cdn.example.com/file.zip",
      "cdn.example.com",
      {},
      -1,
      { trustedHosts: [] },
      ffApi,
      true,
    );
    expect(lgFf.consent.cookies).toBe(true);
    expect(lgFf.headers?.Cookie).toBe("sid=tok123");

    // Manual Smart Refresh picker (`pick_refresh_download`, `tabId = -1`) also attaches cookies when consented.
    const armed = armRefreshState(
      { id: "0190a3f2-7b1c-7d2e-9a4b-000000000002", filename: "big.bin", host: "cdn.example.com" },
      true,
    );
    const seenPayloads: Array<Record<string, unknown>> = [];
    const rr = await executeSmartRefresh(
      armed,
      { id: 77, url: "https://cdn.example.com/big.bin?t=new" },
      {
        request: async (_op, payload) => {
          seenPayloads.push(payload);
          return { v: 1, rid: 1, ok: true, verified_by: "etag" };
        },
        readHeaders: (effUrl, host, item, includeCookies) =>
          readConsentedHeaders(effUrl, host, item, -1, { trustedHosts: [] }, chromeApi, includeCookies),
        cancelBrowserDownload: vi.fn(async () => {}),
        eraseBrowserDownload: vi.fn(async () => {}),
      },
    );
    expect(rr.outcome).toBe("refreshed");
    expect((seenPayloads[0]?.headers as Record<string, string>)?.Cookie).toBe("sid=tok123");
    expect((seenPayloads[0]?.consent as { cookies: boolean })?.cookies).toBe(true);
  });

  it("never falls back when unconsented, unpermitted, or incognito/private", async () => {
    const privateOnlyApi = makeApi([{ id: "1", tabIds: [9] }]);
    expect(await resolveStoreId({}, -1, privateOnlyApi, true)).toBeNull();
    expect(await resolveStoreId({ incognito: true }, -1, makeApi([{ id: "0", tabIds: [1] }]), true)).toBeNull();
    expect(
      await resolveStoreId({ cookieStoreId: "firefox-private" }, -1, makeApi([{ id: "firefox-default", tabIds: [1] }]), true),
    ).toBeNull();

    // Unconsented (`forceCookieConsent = false`) with `tabId = -1` MUST return null & send zero cookies.
    const api = makeApi([{ id: "0", tabIds: [1] }]);
    const unconsented = await readConsentedHeaders(
      "https://cdn.example.com/file.zip",
      "cdn.example.com",
      {},
      -1,
      { trustedHosts: [{ host: "cdn.example.com", includeSubdomains: false }] },
      api,
      false,
    );
    expect(unconsented.consent.cookies).toBe(false);
    expect(unconsented.headers).toBeUndefined();

    // Unpermitted (`hasCookiesPermission = false`) sends zero cookies even with forceCookieConsent=true.
    const denied = await readConsentedHeaders(
      "https://cdn.example.com/file.zip",
      "cdn.example.com",
      {},
      -1,
      { trustedHosts: [] },
      makeApi([{ id: "0", tabIds: [1] }], false),
      true,
    );
    expect(denied.consent.cookies).toBe(false);
    expect(denied.headers).toBeUndefined();
  });
});
