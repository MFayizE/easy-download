// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { describeVideo, type DetectedStream } from "./streamSniffer";
import { startVideoButton, type AskBackground } from "./videoButton";
import { placeButton } from "./videoButton/place";
import { VIDEO_BUTTON_LABEL } from "./videoButton/view";
import { offerVideo, readVideoMessage, videoPage, type VideoRows } from "./videoOffer";

const FILE = "https://cdn.example.com/clip.mp4";
const stream = (url: string, over: Partial<DetectedStream> = {}): DetectedStream => ({
  ...describeVideo(1, new URL(url), "https://example.com/watch"),
  ...over,
});
const hls = stream("https://cdn.example.com/a/master.m3u8", { kind: "hls" });

describe("messages of the button", () => {
  it("lets only four requests through, each with an http(s) address or none", () => {
    expect(readVideoMessage({ type: "video_offer" })).toEqual({ type: "video_offer", src: null });
    expect(readVideoMessage({ type: "video_qualities" })).toEqual({ type: "video_qualities", src: null });
    expect(readVideoMessage({ type: "video_save", src: FILE, tabId: 9 })).toEqual({
      type: "video_save",
      src: new URL(FILE),
    });
    expect(
      readVideoMessage({
        type: "video_save",
        choice: { kind: "media", formatSelector: "bestvideo[height<=1080]+bestaudio", embedSubtitles: true, dest: "C:/" },
      }),
    ).toEqual({
      type: "video_save",
      src: null,
      choice: { kind: "media", formatSelector: "bestvideo[height<=1080]+bestaudio", embedSubtitles: true },
    });
    expect(readVideoMessage({ type: "video_mute_host", choice: { kind: "file" } })).toEqual({ type: "video_mute_host", src: null });
    for (const bad of [
      null,
      "video_offer",
      { type: "get_snapshot" },
      { type: "save_settings", settings: {} },
      { type: "video_save", src: "file:///etc/passwd" },
      { type: "video_save", src: "javascript:alert(1)" },
      { type: "video_save", src: "blob:https://example.com/1" },
      { type: "video_save", src: `${FILE}\n` },
      { type: "video_save", src: null },
      { type: "video_save", choice: { kind: "media", formatSelector: "--exec=calc" } },
      { type: "video_save", choice: { kind: "media", formatSelector: "best\u0000" } },
      { type: "video_save", choice: { kind: "stream", streamUrl: "file:///etc/passwd" } },
      { type: "video_save", choice: { kind: "stream", streamUrl: FILE, variantId: -1 } },
      { type: "video_save", choice: { kind: "stream", streamUrl: FILE, audioId: 2 ** 32 } },
      { type: "video_save", choice: "best" },
      { type: "video_save", choice: null },
    ]) {
      expect(readVideoMessage(bad), JSON.stringify(bad)).toBeNull();
    }
  });

  it("names the page that is open now, and believes that only on the same site", () => {
    const first = "https://www.youtube.com/";
    const second = new URL("https://www.youtube.com/watch?v=2");
    expect(videoPage(second, first)).toBe(second.href);
    expect(videoPage(undefined, first)).toBe(first);
    expect(videoPage(new URL("https://bank.example/account"), first)).toBe(first);
    expect(videoPage(second, "about:srcdoc")).toBeUndefined();
    expect(readVideoMessage({ type: "video_offer", page: second.href })?.page).toEqual(second);
    expect(readVideoMessage({ type: "video_offer", page: "about:blank" })).toEqual({ type: "video_offer", src: null });
  });
});

describe("the place of the button", () => {
  const box = (left: number, top: number, width: number, height: number) =>
    ({ left, top, width, height, right: left + width, bottom: top + height }) as DOMRect;
  const window = { width: 1000, height: 700 };

  it("keeps the list in the window", () => {
    expect(placeButton(box(100, 100, 640, 360), window, "right")).toMatchObject({ offset: 108, inset: 268, panelUp: false, panelShift: 0 });
    expect(placeButton(box(100, 100, 640, 360), window, "left")).toMatchObject({ offset: 108, inset: 108 });
    // Low in the window it opens above, measured from the lower edge.
    const low = placeButton(box(100, 560, 640, 360), window, "right")!;
    expect(low).toMatchObject({ offset: 104, panelUp: true });
    expect(low.panelHeight).toBeLessThanOrEqual(568);
    // A narrow video at the left edge: the list goes over the end of the button.
    const narrow = placeButton(box(0, 100, 210, 150), window, "right")!;
    expect(narrow.inset + narrow.panelWidth - narrow.panelShift).toBe(992);
    // A small frame around a player.
    expect(placeButton(box(0, 0, 240, 180), { width: 240, height: 180 }, "right")).toMatchObject({ panelWidth: 224, panelHeight: 132 });
  });

  it("is nowhere when almost nothing of the video is in the window", () => {
    for (const away of [box(100, -340, 640, 360), box(100, 680, 640, 360), box(-600, 100, 640, 360), box(960, 100, 640, 360)]) {
      expect(placeButton(away, window, "right")).toBeNull();
    }
  });
});

describe("what Downdeck offers for a video", () => {
  const refused = { supported: false, drm: true, variants: [], audio: [] };

  it("takes a plain file at once, and lets the person choose for a stream", () => {
    expect(offerVideo(new URL(FILE), [])).toMatchObject({ kind: "file" });
    expect(offerVideo(new URL(FILE), [hls])).toMatchObject({ kind: "file" });
    expect(offerVideo(new URL(hls.url), [])).toEqual({ kind: "choose" });
    expect(offerVideo(new URL("https://cdn.example.com/live"), [stream("https://cdn.example.com/live", { kind: "dash" })])).toEqual({ kind: "choose" });
  });

  it("uses the streams of the tab, or falls back to page media for MSE videos like YouTube", () => {
    expect(offerVideo(null, [])).toBeNull();
    expect(offerVideo(null, [stream(FILE, { kind: "audio" })])).toBeNull();
    // It can be the file of another video, so the person sees its name first.
    expect(offerVideo(null, [stream(FILE)])).toEqual({ kind: "choose" });
    expect(offerVideo(null, [hls])).toEqual({ kind: "choose" });
    const yt = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
    expect(offerVideo(null, [], yt)).toEqual({ kind: "media", url: new URL(yt) });
    // Even if only audio was sniffed, a YouTube MSE video still delegates the page URL.
    expect(offerVideo(null, [stream(FILE, { kind: "audio" })], yt)).toEqual({ kind: "media", url: new URL(yt) });
  });

  it("offers nothing that is copy-protected", () => {
    const drm = { ...hls, inspection: refused };
    expect(offerVideo(null, [drm])).toBeNull();
    expect(offerVideo(null, [drm], "https://www.youtube.com/watch?v=dQw4w9WgXcQ")).toBeNull();
    expect(offerVideo(new URL(hls.url), [drm])).toBeNull();
  });
});

describe("the button in a page", () => {
  let roots: ShadowRoot[];
  let stop: () => void;
  let ask: ReturnType<typeof vi.fn<AskBackground>>;
  let offer: unknown;
  const showPopover = vi.fn();

  /** A video in the page. jsdom has no layout, no media and no popovers. */
  function addVideo(src: string, box = { left: 100, top: 100, width: 640, height: 360 }): HTMLVideoElement {
    const video = document.createElement("video");
    Object.defineProperty(video, "currentSrc", { value: src });
    video.getBoundingClientRect = () => new DOMRect(box.left, box.top, box.width, box.height);
    document.body.append(video);
    return video;
  }
  const move = (x: number, y: number, target: Element = document.body) => {
    vi.advanceTimersByTime(150);
    const event = new MouseEvent("pointermove", { clientX: x, clientY: y, bubbles: true });
    Object.defineProperty(event, "timeStamp", { value: performance.now() });
    target.dispatchEvent(event);
    return vi.advanceTimersByTimeAsync(0);
  };
  const root = () => roots.at(-1)!;
  const host = () => root().host.parentElement!;
  const button = () => root().querySelector<HTMLButtonElement>("button.main")!;
  const panel = () => root().querySelector<HTMLElement>(".panel")!;
  const message = () => root().querySelector('[role="status"]')?.textContent;
  const buttonNamed = (text: string) => [...root().querySelectorAll("button")].find((b) => b.textContent?.includes(text));
  const asked = (type: string) => ask.mock.calls.map(([m]) => m).filter((m) => m.type === type);
  const page = () => location.href;
  const press = (key: string) => {
    const target = root().activeElement ?? document.body;
    const event = new KeyboardEvent("keydown", { key, bubbles: true, composed: true, cancelable: true });
    target.dispatchEvent(event);
    return event;
  };
  /** A click of the page is not trusted. This stands for a real one. */
  const realClick = (target?: HTMLButtonElement) => {
    const fn = target ? clicksByButton.get(target) : clicksByButton.get(button());
    fn!({ isTrusted: true, stopPropagation: () => {} } as unknown as Event);
    return vi.advanceTimersByTimeAsync(0);
  };
  let clicksByButton: Map<HTMLButtonElement, (event: Event) => void>;
  let list: VideoRows;

  beforeEach(() => {
    vi.useFakeTimers();
    roots = [];
    clicksByButton = new Map();
    offer = "file";
    list = {
      title: "Sample Video",
      durationMs: 252_000,
      rows: [
        { label: "1080p", format: "MP4", size: "~48 MB", pick: { kind: "media", formatSelector: "bestvideo[height<=1080]+bestaudio" } },
        { label: "720p", format: "MP4", size: "~22 MB", pick: { kind: "media", formatSelector: "bestvideo[height<=720]+bestaudio" } },
        { label: "Audio only", format: "M4A", size: "~3 MB", pick: { kind: "media", formatSelector: "bestaudio/best" } },
      ],
    };
    ask = vi.fn<AskBackground>(async ({ type }) => {
      if (type === "video_offer") return { offer };
      if (type === "video_qualities") return list;
      if (type === "video_mute_host") return { ok: true };
      return { ok: true, text: "Sent to Downdeck" };
    });
    showPopover.mockClear();
    HTMLElement.prototype.showPopover = showPopover;
    vi.stubGlobal("DOMRect", class {
      constructor(public left: number, public top: number, public width: number, public height: number) {}
      get right() { return this.left + this.width; }
      get bottom() { return this.top + this.height; }
    });
    for (const [key, value] of [["clientWidth", 1280], ["clientHeight", 720]] as const) {
      Object.defineProperty(document.documentElement, key, { value, configurable: true });
    }
    const attach = Element.prototype.attachShadow;
    vi.spyOn(Element.prototype, "attachShadow").mockImplementation(function (this: Element, init) {
      const made = attach.call(this, init);
      expect(init.mode).toBe("closed");
      roots.push(made);
      return made;
    });
    const add = HTMLButtonElement.prototype.addEventListener;
    vi.spyOn(HTMLButtonElement.prototype, "addEventListener").mockImplementation(function (
      this: HTMLButtonElement,
      type: string,
      listener: EventListenerOrEventListenerObject,
    ) {
      if (type === "click") clicksByButton.set(this, listener as (event: Event) => void);
      add.call(this, type, listener);
    });
    stop = startVideoButton(ask, () => true);
  });
  afterEach(() => {
    stop();
    document.body.replaceChildren();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("appears over a video, at its corner, and goes when the pointer leaves or rests", async () => {
    addVideo(FILE);
    await move(10, 10);
    expect(ask).not.toHaveBeenCalled();
    expect(document.body.children).toHaveLength(1);

    await move(300, 200);
    expect(ask).toHaveBeenCalledWith({ type: "video_offer", src: FILE, page: page() });
    expect(host().isConnected).toBe(true);
    expect(showPopover).toHaveBeenCalledTimes(1);
    expect(button().textContent).toBe(VIDEO_BUTTON_LABEL);
    expect([host().style.top, host().style.right]).toEqual(["108px", "548px"]);

    // It stays while the pointer rests on it, and goes also when the pointer leaves the window from there.
    host().dispatchEvent(new Event("pointerenter"));
    vi.advanceTimersByTime(20_000);
    expect(host().isConnected).toBe(true);
    host().dispatchEvent(new Event("pointerleave"));
    vi.advanceTimersByTime(500);
    expect(host().isConnected).toBe(false);

    await move(300, 200);
    await move(10, 10);
    vi.advanceTimersByTime(500);
    expect(host().isConnected).toBe(false);

    await move(300, 200);
    expect(host().isConnected).toBe(true);
    vi.advanceTimersByTime(3_100);
    expect(host().isConnected).toBe(false);
  });

  it("asks once while the pointer moves, and again later when there was nothing to load", async () => {
    offer = null;
    addVideo("blob:https://example.com/1");
    await move(300, 200);
    await move(310, 200);
    expect(ask.mock.calls).toEqual([[{ type: "video_offer", page: page() }]]);
    expect(host().isConnected).toBe(false);
    offer = "choose";
    vi.advanceTimersByTime(2_000);
    await move(320, 200);
    expect(ask).toHaveBeenCalledTimes(2);
    expect(host().isConnected).toBe(true);
  });

  it("does not appear for small, copy-protected or live camera videos, nor without a source", async () => {
    addVideo(FILE, { left: 100, top: 100, width: 199, height: 360 });
    await move(150, 200);
    document.body.replaceChildren();
    Object.defineProperty(addVideo(FILE), "mediaKeys", { value: {} });
    await move(300, 200);
    document.body.replaceChildren();
    Object.defineProperty(addVideo(""), "srcObject", { value: { getTracks: () => [] } });
    await move(300, 200);
    document.body.replaceChildren();
    addVideo("");
    await move(300, 200);
    expect(ask).not.toHaveBeenCalled();
    expect(host().isConnected).toBe(false);
  });

  it("ignores a click that the page has made, and shows the answer to a real one", async () => {
    addVideo(FILE);
    await move(300, 200);
    button().click();
    button().dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(ask).toHaveBeenCalledTimes(1);

    await realClick();
    expect(ask).toHaveBeenLastCalledWith({ type: "video_save", src: FILE, page: page() });
    expect(message()).toBe("Sent to Downdeck");
    vi.advanceTimersByTime(4_100);
    expect(host().isConnected).toBe(false);
  });

  it("does not come for events that the page has made", async () => {
    stop();
    stop = startVideoButton(ask);
    const video = addVideo(FILE);
    await move(300, 200);
    video.tabIndex = 0;
    video.dispatchEvent(new FocusEvent("focusin", { bubbles: true, composed: true }));
    await vi.advanceTimersByTimeAsync(0);
    expect(ask).not.toHaveBeenCalled();
    expect(host().isConnected).toBe(false);
  });

  it("does nothing on a click while the page has hidden it, and puts its look back", async () => {
    addVideo(FILE);
    await move(300, 200);
    host().style.setProperty("opacity", "0", "important");
    await realClick();
    expect(asked("video_save")).toHaveLength(0);

    vi.advanceTimersByTime(600);
    expect(host().style.opacity).toBe("");
    await realClick();
    expect(asked("video_save")).toHaveLength(1);
  });

  it("sends a file once, however often the person clicks, also after the button was away", async () => {
    addVideo(FILE);
    await move(300, 200);
    let finish: (answer: unknown) => void = () => {};
    ask.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
    void realClick();
    await realClick();
    vi.spyOn(document.querySelector("video")!, "getBoundingClientRect").mockReturnValueOnce(new DOMRect(0, -900, 640, 360));
    document.dispatchEvent(new Event("scroll"));
    expect(host().isConnected).toBe(false);
    await move(310, 200);
    await realClick();
    expect(asked("video_save")).toHaveLength(1);

    finish({ ok: true, text: "Sent to Downdeck" });
    await vi.advanceTimersByTimeAsync(0);
    await realClick();
    expect(asked("video_save")).toHaveLength(1);
    vi.advanceTimersByTime(3_100);
    await move(320, 200);
    await realClick();
    expect(asked("video_save")).toHaveLength(2);
  });

  it.each([
    ["a reason", { ok: false, text: "Downdeck is not running." }, "Downdeck is not running."],
    ["no answer at all", undefined, "Downdeck did not answer."],
  ])("shows a problem long enough to read it: %s", async (_, answer, text) => {
    ask.mockImplementation(async ({ type }) => (type === "video_offer" ? { offer } : answer));
    addVideo(FILE);
    await move(300, 200);
    await realClick();
    // The list was below the pointer and is gone.
    host().dispatchEvent(new Event("pointerleave"));
    vi.advanceTimersByTime(7_000);
    expect(host().isConnected).toBe(true);
    expect(message()).toContain(text);
    vi.advanceTimersByTime(3_000);
    expect(host().isConnected).toBe(false);
  });

  it("gets the next place for the Tab key after the video or a button of the player", async () => {
    const video = addVideo(FILE);
    const play = document.createElement("button");
    const link = document.createElement("a");
    document.body.append(play, link);
    const box = (x: number) => () => new DOMRect(x, 400, 20, 20);
    const focus = (element: HTMLElement) => {
      vi.spyOn(element, "matches").mockReturnValue(true);
      element.dispatchEvent(new FocusEvent("focusin", { bubbles: true, composed: true }));
      return vi.advanceTimersByTimeAsync(0);
    };
    play.getBoundingClientRect = box(110);
    link.getBoundingClientRect = box(10);
    await focus(video);
    expect(video.nextSibling).toBe(host());
    await focus(play);
    expect(document.body.lastChild).toBe(host());
    expect(showPopover).toHaveBeenLastCalledWith({ source: play });
    vi.advanceTimersByTime(20_000);
    expect(host().isConnected).toBe(true);
    await focus(link);
    expect(host().isConnected).toBe(false);
  });

  it("stays while the keyboard has it", async () => {
    addVideo(FILE);
    await move(300, 200);
    button().focus();
    const matches = vi.spyOn(button(), "matches").mockImplementation((s) => s === ":focus-visible");
    vi.advanceTimersByTime(20_000);
    expect(host().isConnected).toBe(true);
    matches.mockReturnValue(false);
    vi.advanceTimersByTime(3_100);
    expect(host().isConnected).toBe(false);
  });

  it("shows an answer only as text", async () => {
    ask.mockImplementation(async ({ type }) => (type === "video_offer" ? { offer } : { text: "<img src=x>" }));
    addVideo(FILE);
    await move(300, 200);
    await realClick();
    expect(root().querySelector("img")).toBeNull();
    expect(root().textContent).toContain("<img src=x>");
  });

  it("appears for page-media videos (e.g. YouTube MSE) and re-checks after SPA navigation", async () => {
    offer = "media";
    addVideo("blob:https://www.youtube.com/1");
    await move(300, 200);
    expect(ask).toHaveBeenCalledTimes(1);
    expect(host().isConnected).toBe(true);

    history.pushState({}, "", "/watch?v=next");
    await move(310, 200);
    expect(ask).toHaveBeenCalledTimes(2);
    expect(host().isConnected).toBe(true);
    history.replaceState({}, "", "/");
  });

  it("opens an in-page quality dropdown for YouTube/MSE videos and downloads the selected quality", async () => {
    offer = "media";
    addVideo("blob:https://www.youtube.com/1");
    await move(300, 200);
    expect(host().isConnected).toBe(true);

    await realClick();
    expect(ask).toHaveBeenCalledWith({ type: "video_qualities", page: page() });
    const opts = [...root().querySelectorAll<HTMLButtonElement>("button.row")];
    expect(opts).toHaveLength(3);
    expect(opts[0]!.textContent).toContain("1080p");
    expect(opts[0]!.textContent).toContain("~48 MB");
    expect(opts[2]!.textContent).toContain("Audio only");

    // Stays open even while timers advance until user picks or closes.
    vi.advanceTimersByTime(10_000);
    expect(panel().hidden).toBe(false);

    await realClick(opts[0]);
    expect(ask).toHaveBeenLastCalledWith({
      type: "video_save",
      choice: { kind: "media", formatSelector: "bestvideo[height<=1080]+bestaudio" },
      page: page(),
    });
    expect(panel().hidden).toBe(true);
  });

  describe("the list", () => {
    const openList = async () => {
      offer = "media";
      const video = addVideo("blob:https://www.youtube.com/1");
      await move(300, 200);
      await realClick();
      return video;
    };
    afterEach(() => history.replaceState({}, "", "/"));

    it("closes when the page goes on to another video, so that no click takes the wrong one", async () => {
      await openList();
      const old = buttonNamed("1080p");
      history.pushState({}, "", "/watch?v=next");
      await realClick(old);
      expect(asked("video_save")).toEqual([]);
      expect(host().isConnected).toBe(false);

      await move(310, 200);
      await realClick();
      expect(asked("video_qualities").at(-1)).toEqual({ type: "video_qualities", page: page() });
      history.pushState({}, "", "/watch?v=third");
      vi.advanceTimersByTime(500);
      expect(host().isConnected).toBe(false);
    });

    it("is asked for again after a choice that did not work", async () => {
      await openList();
      const plain = ask.getMockImplementation()!;
      ask.mockImplementation(async (m) => (m.type === "video_save" ? { ok: false, text: "No." } : await plain(m)));
      await realClick(buttonNamed("1080p") as HTMLButtonElement);
      expect(message()).toBe("No.");
      await realClick();
      expect(asked("video_qualities")).toHaveLength(2);
    });

    it("sends no best quality for a page that is gone", async () => {
      list = { rows: [], error: "Downdeck could not read this video.", best: true };
      await openList();
      history.pushState({}, "", "/watch?v=other");
      await realClick(buttonNamed("best quality") as HTMLButtonElement);
      expect(asked("video_save")).toEqual([]);
    });

    it("goes with its video", async () => {
      (await openList()).remove();
      vi.advanceTimersByTime(500);
      expect(host().isConnected).toBe(false);
    });

    it("is asked for once and kept, but not after a problem", async () => {
      const rows = list;
      list = { rows: [], error: "Downdeck could not read this video.", again: true, best: true };
      await openList();
      expect(root().querySelector('[role="alert"]')?.textContent).toBe("Downdeck could not read this video.");
      list = rows;
      await realClick(buttonNamed("Try again") as HTMLButtonElement);
      expect(root().querySelectorAll(".row")).toHaveLength(3);
      await realClick();
      expect(panel().hidden).toBe(true);
      await realClick();
      expect(root().querySelectorAll(".row")).toHaveLength(3);
      expect(asked("video_qualities")).toHaveLength(2);
    });

    it("offers the best quality without a list only where that can work", async () => {
      list = { rows: [], error: "Downdeck could not read this video.", again: true, best: true };
      await openList();
      await realClick(buttonNamed("best quality") as HTMLButtonElement);
      expect(asked("video_save").at(-1)).toMatchObject({ choice: { kind: "media" } });
      vi.advanceTimersByTime(5_000);
      list = { rows: [], error: "This video is copy-protected." };
      await move(320, 200);
      await realClick();
      expect(panel().textContent).toContain("copy-protected");
      expect(buttonNamed("best quality") ?? buttonNamed("Try again")).toBeUndefined();
    });

    it("shows the extras only for the video of a page, and the playlist only on one", async () => {
      await openList();
      const shown = () => [...root().querySelectorAll<HTMLElement>(".extras label")].filter((l) => !l.closest("[hidden]")).map((l) => l.textContent);
      expect(shown()).toEqual(["Subtitles", "Thumbnail"]);
      // The styles must not bring back what is hidden.
      expect(root().querySelector("style")!.textContent).toContain("[hidden] { display: none !important; }");
      history.pushState({}, "", "/watch?v=1&list=PL1");
      vi.advanceTimersByTime(500);
      await move(310, 200);
      await realClick();
      expect(shown()).toEqual(["Subtitles", "Thumbnail", "Whole playlist"]);
      root().querySelectorAll<HTMLInputElement>("input").forEach((input) => (input.checked = true));
      await realClick(buttonNamed("720p") as HTMLButtonElement);
      expect(asked("video_save").at(-1)).toMatchObject({
        choice: { embedSubtitles: true, embedThumbnail: true, allowPlaylist: true },
      });
    });

    it("works with the keyboard, and Escape closes only the list", async () => {
      await openList();
      button().focus();
      await realClick();
      await realClick();
      const focused = () => root().activeElement?.textContent ?? "";
      const pageKeys = vi.fn();
      document.addEventListener("keydown", pageKeys);
      expect(focused()).toContain("1080p");
      press("ArrowDown");
      expect(focused()).toContain("720p");
      press("ArrowUp");
      press("ArrowUp");
      expect(focused()).toBe("Hide on this site");
      press("Home");
      expect(focused()).toContain("1080p");
      expect(press("Escape").defaultPrevented).toBe(true);
      expect(panel().hidden).toBe(true);
      expect(root().activeElement).toBe(button());
      expect(button().getAttribute("aria-expanded")).toBe("false");
      press("ArrowDown");
      await vi.advanceTimersByTimeAsync(0);
      expect(panel().hidden).toBe(false);
      expect(pageKeys).not.toHaveBeenCalled();
      // A choice does not throw the keyboard back to the top of the page.
      await realClick(buttonNamed("1080p") as HTMLButtonElement);
      expect(root().activeElement).toBe(button());
      document.removeEventListener("keydown", pageKeys);
    });

    it("hides the button on this site, also for a plain file, and gives the focus back", async () => {
      offer = "file";
      const field = document.createElement("input");
      document.body.append(field);
      field.focus();
      addVideo(FILE);
      await move(300, 200);
      const more = root().querySelector<HTMLButtonElement>("button.more")!;
      expect(more.hidden).toBe(false);
      more.focus();
      await realClick(more);
      offer = null;
      await realClick(buttonNamed("Hide on this site") as HTMLButtonElement);
      expect(asked("video_mute_host")).toHaveLength(1);
      expect(host().isConnected).toBe(false);
      expect(document.activeElement).toBe(field);
      // The old offer does not count any more.
      await move(310, 200);
      expect(host().isConnected).toBe(false);
    });
  });

  it("opens the list when a file turns out to be a stream", async () => {
    const plain = ask.getMockImplementation()!;
    ask.mockImplementation(async (m) => (m.type === "video_save" ? { offer: "choose" } : await plain(m)));
    addVideo(FILE);
    await move(300, 200);
    await realClick();
    expect(root().querySelectorAll(".row")).toHaveLength(3);
  });

  it("asks again after a while, because the button can have been switched off", async () => {
    addVideo(FILE);
    await move(300, 200);
    offer = null;
    vi.advanceTimersByTime(30_000);
    await move(310, 200);
    expect(asked("video_offer")).toHaveLength(2);
    expect(host().isConnected).toBe(false);
  });

  it("keeps its clicks from the page, and stays usable in a modal dialog", async () => {
    const seen = vi.fn();
    for (const type of ["click", "mousedown", "pointerdown", "touchstart", "focusin"]) document.addEventListener(type, seen);
    const dialog = document.createElement("dialog");
    dialog.setAttribute("open", "");
    document.body.append(dialog);
    dialog.append(addVideo(FILE));
    await move(300, 200);
    expect(host().parentElement).toBe(dialog);
    for (const type of ["click", "mousedown", "pointerdown", "touchstart", "focusin"]) {
      button().dispatchEvent(new Event(type, { bubbles: true, composed: true }));
    }
    expect(seen).not.toHaveBeenCalled();
    for (const type of ["click", "mousedown", "pointerdown", "touchstart", "focusin"]) document.removeEventListener(type, seen);
  });

  it("leaves nothing in the page after its end", async () => {
    addVideo(FILE);
    await move(300, 200);
    stop();
    expect(document.body.children).toHaveLength(1);
    await move(310, 200);
    expect(document.body.children).toHaveLength(1);
  });
});
