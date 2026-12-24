/**
 * The download button on videos. It runs in the pages, so it changes nothing there except for its own
 * element, and it only asks the background page: that decides and does everything.
 */
export type AskBackground = (message: {
  type: "video_offer" | "video_save";
  src?: string;
}) => Promise<Record<string, unknown> | undefined>;

export const VIDEO_BUTTON_LABEL = "Download with Downdeck";
const MIN_WIDTH = 200;
const MIN_HEIGHT = 112;
const LOOK_EVERY_MS = 100;
/** A video that has nothing to load yet may get its stream when it starts to play. */
const ASK_AGAIN_MS = 2_000;
/** How long the button stays while the pointer rests on the video. */
const REST_MS = 3_000;
const LEAVE_MS = 400;
const RESULT_MS = 4_000;

/* The values of docs/design/MASTER.md: no style sheet of the extension reaches into a page. */
const CSS = `
:host {
  display: flex !important;
  flex-direction: column !important;
  align-items: flex-end !important;
  gap: 4px !important;
}
button, p {
  box-sizing: border-box;
  margin: 0;
  border: 1px solid #ffffff;
  border-radius: 4px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.18);
  font: 500 12px/18px system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  white-space: nowrap;
}
button { height: 28px; padding: 0 10px; background: #1f5fd1; color: #ffffff; cursor: pointer; }
button:hover { background: #184db0; }
button[aria-disabled="true"] { cursor: default; }
button:focus-visible { outline: 2px solid #1f5fd1; outline-offset: 2px; }
p { padding: 4px 10px; background: #ffffff; color: #0b1220; }
p:empty { display: none; }
@media (prefers-color-scheme: dark) {
  button { border-color: #0b1220; background: #6ea4ff; color: #0b1220; }
  button:hover { background: #8ab6ff; }
  button:focus-visible { outline-color: #6ea4ff; }
  p { border-color: #6c80a1; background: #111b2e; color: #f1f5fd; }
}
`;

/** What to ask for: an address, nothing for a video that the page feeds itself, `null` for no button. */
export function videoSource(video: HTMLVideoElement): { src?: string } | null {
  if (video.mediaKeys) return null;
  const { srcObject } = video;
  // A camera or a call.
  if (srcObject && "getTracks" in srcObject) return null;
  const src = video.currentSrc || video.src;
  if (/^https?:/i.test(src)) return { src };
  return srcObject || src.startsWith("blob:") ? {} : null;
}

/** Starts the button and returns what ends it. */
export function startVideoButton(ask: AskBackground): () => void {
  const host = document.createElement("div");
  host.popover = "manual";
  // Not the shadow of the popover itself: browsers would leave that out of the order of the Tab key.
  const inner = document.createElement("div");
  host.append(inner);
  const root = inner.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent = CSS;
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = VIDEO_BUTTON_LABEL;
  const result = document.createElement("p");
  result.setAttribute("role", "status");
  root.append(style, button, result);

  /** The video below the pointer or the focus, and the one that has the button. */
  let wanted: HTMLVideoElement | null = null;
  let shown: HTMLVideoElement | null = null;
  /** What had the keyboard focus when the button got its place in the order of the Tab key. */
  let follows: HTMLElement | undefined;
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  let lookedAt = -Infinity;
  let asked: { video: HTMLVideoElement; src?: string; at: number; offered: boolean } | null = null;
  let saving = false;

  const hide = (): void => {
    clearTimeout(hideTimer);
    wanted = null;
    shown = null;
    result.textContent = "";
    host.remove();
  };

  const hideIn = (ms: number): void => {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      // It stays for the keyboard. A click with the mouse leaves the focus here too.
      if (saving || button.matches(":focus-visible")) hideIn(ms);
      else hide();
    }, ms);
  };

  const place = (): void => {
    if (!shown) return;
    const box = shown.getBoundingClientRect();
    const { clientWidth, clientHeight } = document.documentElement;
    if (!shown.isConnected || !bigEnough(box) || box.bottom < 48 || box.top > clientHeight - 48) {
      hide();
      return;
    }
    const top = Math.max(8, box.top + 8);
    const right = Math.max(8, clientWidth - box.right + 8);
    host.style.cssText = `all: initial !important; position: fixed !important; top: ${top}px !important; right: ${right}px !important;`;
  };

  /** `focused`: the element with the keyboard focus, after which the Tab key must reach the button. */
  const show = async (video: HTMLVideoElement, focused?: HTMLElement): Promise<void> => {
    const request = videoSource(video);
    wanted = video;
    if (!request) {
      if (shown) hide();
      return;
    }
    const known = asked?.video === video && asked.src === request.src ? asked : null;
    if (!known?.offered) {
      const now = performance.now();
      if (known && now - known.at < ASK_AGAIN_MS) return;
      const mine: typeof asked = { video, src: request.src, at: now, offered: false };
      asked = mine;
      const reply = await ask({ type: "video_offer", ...request }).catch(() => undefined);
      mine.offered = reply?.offer === "file" || reply?.offer === "choose";
      // The pointer has left, or is on another video by now.
      if (wanted !== video) return;
      if (!mine.offered) {
        if (shown) hide();
        return;
      }
    }
    shown = video;
    place();
    if (!shown || (host.isConnected && (!focused || focused === follows))) return;
    follows = focused;
    // The button of a player passes the focus on to a popover, a video with its own controls does not.
    if (focused === video) video.after(host);
    else document.body.append(host);
    // Above everything in the page.
    host.showPopover(focused && focused !== video ? { source: focused } : {});
  };

  const save = async (video: HTMLVideoElement): Promise<void> => {
    const source = videoSource(video);
    if (!source || saving) return;
    saving = true;
    button.setAttribute("aria-disabled", "true");
    result.textContent = "Sending…";
    const reply = await ask({ type: "video_save", ...source }).catch(() => undefined);
    saving = false;
    button.removeAttribute("aria-disabled");
    result.textContent = typeof reply?.text === "string" ? reply.text : "";
    // For example, the button was switched off in the meantime.
    asked = null;
    hideIn(RESULT_MS);
  };

  const onMove = (event: PointerEvent): void => {
    if (event.timeStamp - lookedAt < LOOK_EVERY_MS) return;
    lookedAt = event.timeStamp;
    if (event.target === inner) {
      hideIn(REST_MS);
      return;
    }
    const video = videoAt(event.clientX, event.clientY, event);
    if (video) {
      hideIn(REST_MS);
      void show(video);
    } else if (wanted) {
      wanted = null;
      hideIn(LEAVE_MS);
    }
  };

  const onFocus = (event: FocusEvent): void => {
    if (event.target === inner) return;
    const focused = event.composedPath()[0];
    // After a click on the player, the button must not stay on the picture.
    if (!(focused instanceof HTMLElement) || !focused.matches(":focus-visible")) return;
    const box = focused.getBoundingClientRect();
    const video = videoAt(box.left + box.width / 2, box.top + box.height / 2, event);
    if (video) {
      clearTimeout(hideTimer);
      void show(video, focused);
    } else if (wanted) {
      hide();
    }
  };

  button.addEventListener("click", (event) => {
    event.stopPropagation();
    // Only a real click or key press, never one that the page has made.
    if (event.isTrusted && shown) void save(shown);
  });
  // The shortcuts of a player would take the space bar away.
  for (const type of ["keydown", "keyup"] as const) root.addEventListener(type, (e) => e.stopPropagation());

  const passive = { capture: true, passive: true } as const;
  document.addEventListener("pointermove", onMove, passive);
  document.addEventListener("focusin", onFocus, passive);
  document.addEventListener("scroll", place, passive);
  window.addEventListener("resize", place);
  return () => {
    hide();
    document.removeEventListener("pointermove", onMove, passive);
    document.removeEventListener("focusin", onFocus, passive);
    document.removeEventListener("scroll", place, passive);
    window.removeEventListener("resize", place);
  };
}

function bigEnough(box: DOMRect): boolean {
  return box.width >= MIN_WIDTH && box.height >= MIN_HEIGHT;
}

/** Players lay their controls over the video, so the target of an event is mostly something else. */
function videoAt(x: number, y: number, event: Event): HTMLVideoElement | undefined {
  const roots = event.composedPath().filter((node) => node instanceof ShadowRoot);
  const here = [document, ...roots]
    .flatMap((root) => [...root.querySelectorAll("video")])
    .filter((video) => {
      const box = video.getBoundingClientRect();
      return bigEnough(box) && x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
    });
  return here.find((video) => !video.paused) ?? here[0];
}
