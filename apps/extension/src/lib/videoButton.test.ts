// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { describeVideo, type DetectedStream } from "./streamSniffer";
import { startVideoButton, VIDEO_BUTTON_LABEL, type AskBackground } from "./videoButton";
import { isYouTube, offerVideo, readVideoMessage } from "./videoOffer";

const FILE = "https://cdn.example.com/clip.mp4";
const stream = (url: string, over: Partial<DetectedStream> = {}): DetectedStream => ({
  ...describeVideo(1, new URL(url), "https://example.com/watch"),
  ...over,
});
const hls = stream("https://cdn.example.com/a/master.m3u8", { kind: "hls" });

describe("messages of the button", () => {
  it("lets only two requests through, each with an http(s) address or none", () => {
    expect(readVideoMessage({ type: "video_offer" })).toEqual({ type: "video_offer", src: null });
    expect(readVideoMessage({ type: "video_save", src: FILE, tabId: 9 })).toEqual({
      type: "video_save",
      src: new URL(FILE),
    });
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
    ]) {
      expect(readVideoMessage(bad), JSON.stringify(bad)).toBeNull();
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

  it("uses the streams of the tab for a video that the page feeds itself", () => {
    expect(offerVideo(null, [])).toBeNull();
    expect(offerVideo(null, [stream(FILE, { kind: "audio" })])).toBeNull();
    // It can be the file of another video, so the person sees its name first.
    expect(offerVideo(null, [stream(FILE)])).toEqual({ kind: "choose" });
    expect(offerVideo(null, [hls])).toEqual({ kind: "choose" });
  });

  it("offers nothing that is copy-protected or comes from YouTube", () => {
    const drm = { ...hls, inspection: refused };
    expect(offerVideo(null, [drm])).toBeNull();
    expect(offerVideo(new URL(hls.url), [drm])).toBeNull();
    const youtube = "https://rr1.googlevideo.com/videoplayback";
    expect(offerVideo(null, [stream(youtube)])).toBeNull();
    expect(offerVideo(new URL(youtube), [])).toBeNull();
    expect(["youtube.com", "m.youtube.com", "www.youtube-nocookie.com", "youtu.be"].every(isYouTube)).toBe(true);
    expect(["notyoutube.com", "youtube.com.example", "example.com"].some(isYouTube)).toBe(false);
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
  const button = () => root().querySelector("button")!;
  /** A click of the page is not trusted. This stands for a real one. */
  const realClick = () => {
    clicks.at(-1)!({ isTrusted: true, stopPropagation: () => {} } as unknown as Event);
    return vi.advanceTimersByTimeAsync(0);
  };
  let clicks: Array<(event: Event) => void>;

  beforeEach(() => {
    vi.useFakeTimers();
    roots = [];
    clicks = [];
    offer = "file";
    ask = vi.fn<AskBackground>(async ({ type }) => (type === "video_offer" ? { offer } : { text: "Sent to Downdeck" }));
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
      if (type === "click") clicks.push(listener as (event: Event) => void);
      add.call(this, type, listener);
    });
    stop = startVideoButton(ask);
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
    expect(ask).toHaveBeenCalledWith({ type: "video_offer", src: FILE });
    expect(host().isConnected).toBe(true);
    expect(showPopover).toHaveBeenCalledTimes(1);
    expect(button().textContent).toBe(VIDEO_BUTTON_LABEL);
    expect([host().style.top, host().style.right]).toEqual(["108px", "548px"]);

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
    expect(ask.mock.calls).toEqual([[{ type: "video_offer" }]]);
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
    expect(ask).toHaveBeenLastCalledWith({ type: "video_save", src: FILE });
    expect(root().querySelector('[role="status"]')?.textContent).toBe("Sent to Downdeck");
    vi.advanceTimersByTime(4_100);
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

  it("leaves nothing in the page after its end", async () => {
    addVideo(FILE);
    await move(300, 200);
    stop();
    expect(document.body.children).toHaveLength(1);
    await move(310, 200);
    expect(document.body.children).toHaveLength(1);
  });
});
