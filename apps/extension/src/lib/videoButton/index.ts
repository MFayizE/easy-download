import type { VideoExtras, VideoPick, VideoRequest, VideoRows } from "../videoOffer";
import { freeSide, placeButton, windowSize, type Side } from "./place";
import { videoAt, videoBox, videoSource } from "./target";
import { createView } from "./view";

export type AskBackground = (message: VideoRequest) => Promise<unknown>;

const LOOK_EVERY_MS = 100;
/** A video that has nothing to load yet may get its stream when it starts to play. */
const ASK_AGAIN_MS = 2_000;
/** The person can switch the button off, or hide it on this site in another tab. */
const OFFER_LASTS_MS = 30_000;
/** The list stays valid for a while, so that closing it does not cost a second search. */
const LIST_LASTS_MS = 120_000;
/** The page can move, change or remove the video without any event. */
const WATCH_EVERY_MS = 500;
/** How long the button stays while the pointer rests on the video. */
const REST_MS = 3_000;
const LEAVE_MS = 400;
const RESULT_MS = 3_000;
const PROBLEM_MS = 8_000;
const NO_ANSWER = "Downdeck did not answer. Load the page again, then try once more.";

type Offer = "file" | "choose" | "media";
interface Asked {
  video: HTMLVideoElement;
  key: string;
  at: number;
  offer: Offer | null;
}
interface List {
  video: HTMLVideoElement;
  key: string;
  at: number;
  answer: Promise<VideoRows | undefined>;
}

const isOffer = (v: unknown): v is Offer => v === "file" || v === "choose" || v === "media";
/** The same video element can show another video later, on another address of the same page. */
const keyOf = (source: { src?: string } | null): string => `${location.href}\n${source?.src ?? ""}`;

/**
 * Runs the button on the videos of this page, and returns what ends it. The page can make events of its
 * own, with which it could bring the button to where the person clicks next: `isReal` tells them apart.
 */
export function startVideoButton(ask: AskBackground, isReal = (event: Event): boolean => event.isTrusted): () => void {
  const view = createView({
    main: () => void onMain(),
    more: () => onOpener(),
    pick: ({ pick }, extras) => void onPick({ ...pick, ...extras }),
    best: () => void onPick({ kind: "media" }),
    again: () => void openMenu(),
    hideHere: () => void onHideHere(),
  });
  const { host, root } = view;

  /** The video below the pointer or the focus, and the one that has the button. */
  let wanted: HTMLVideoElement | null = null;
  let shown: HTMLVideoElement | null = null;
  let side: Side = "right";
  /** What had the keyboard focus when the button got its place in the order of the Tab key. */
  let follows: HTMLElement | undefined;
  /** What had the focus before the button got it. */
  let cameFrom: HTMLElement | null = null;
  let givingBack = false;
  let asked: Asked | null = null;
  let list: List | null = null;
  let menu: { key: string } | null = null;
  let overButton = false;
  /** From a click until its answer has been shown, so that a second click starts no second download. */
  let busy = false;
  let lookedAt = -Infinity;
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  /** Runs while the answer to a click can be read. */
  let resultTimer: ReturnType<typeof setTimeout> | undefined;
  let watchTimer: ReturnType<typeof setInterval> | undefined;

  const send = async (request: VideoRequest): Promise<Record<string, unknown> | undefined> => {
    const answer: unknown = await ask({ ...request, page: location.href }).catch(() => undefined);
    return answer && typeof answer === "object" ? (answer as Record<string, unknown>) : undefined;
  };

  const setBusy = (value: boolean): void => {
    busy = value;
    view.setBusy(value);
  };

  const closeMenu = (): void => {
    if (!menu) return;
    menu = null;
    view.close();
    hideIn(REST_MS);
  };

  const showResult = (ok: boolean, text: string): void => {
    view.setMessage(text, ok ? "ok" : "err");
    clearTimeout(resultTimer);
    resultTimer = setTimeout(
      () => {
        resultTimer = undefined;
        if (ok) setBusy(false);
        view.setMessage("");
        hideIn(LEAVE_MS);
      },
      ok ? RESULT_MS : PROBLEM_MS,
    );
  };

  /** Takes the button away. A download that is being sent goes on. */
  const hide = (): void => {
    const hadFocus = root.activeElement !== null;
    wanted = null;
    shown = null;
    overButton = false;
    closeMenu();
    clearTimeout(hideTimer);
    clearInterval(watchTimer);
    view.setMessage("");
    host.remove();
    if (hadFocus && cameFrom?.isConnected) {
      givingBack = true;
      cameFrom.focus({ preventScroll: true });
      givingBack = false;
    }
    cameFrom = null;
  };

  const hideIn = (ms: number): void => {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      const isUsed = menu !== null || overButton || root.activeElement?.matches(":focus-visible");
      const stays = isUsed || busy || resultTimer !== undefined;
      if (stays) hideIn(ms);
      else hide();
    }, ms);
  };

  const place = (): void => {
    if (!shown) return;
    const box = videoBox(shown);
    const spot = box && placeButton(box, windowSize(), side);
    if (spot) view.place(spot, side);
    else hide();
  };

  /** While the button is there: follows the video, and lets go of one that is gone or shows something else. */
  const watch = (): void => {
    if (shown && asked?.video === shown && asked.key !== keyOf(videoSource(shown))) {
      asked = null;
      if (!busy) hide();
      return;
    }
    place();
  };

  /** `focused`: the element with the keyboard focus, after which the Tab key must reach the button. */
  const show = async (video: HTMLVideoElement, focused?: HTMLElement): Promise<void> => {
    wanted = video;
    const source = videoSource(video);
    if (!source) {
      if (shown && !menu && !busy) hide();
      return;
    }
    const key = keyOf(source);
    const now = performance.now();
    let known = asked?.video === video && asked.key === key ? asked : null;
    if (!known || now - known.at >= (known.offer ? OFFER_LASTS_MS : ASK_AGAIN_MS)) {
      // An offer that is only old counts until the new answer is there.
      const mine: Asked = { video, key, at: now, offer: known?.offer ?? null };
      asked = known = mine;
      const answer = await send({ type: "video_offer", ...source });
      mine.offer = isOffer(answer?.offer) ? answer.offer : null;
      // The pointer has left, or is on another video by now.
      if (asked !== mine || wanted !== video) return;
    }
    if (!known.offer) {
      if (shown && !menu && !busy) hide();
      return;
    }
    if (menu || (busy && shown)) return;
    attach(video, known.offer, focused);
  };

  const attach = (video: HTMLVideoElement, offer: Offer, focused?: HTMLElement): void => {
    const box = videoBox(video);
    if (!box) return;
    if (shown !== video) side = freeSide(box, host);
    shown = video;
    view.setKind(offer === "file");
    place();
    if (!shown || (host.isConnected && (!focused || focused === follows))) return;
    follows = focused;
    // The button of a player passes the focus on to a popover, a video with its own controls does not.
    if (focused === video) video.after(host);
    // Outside of an open modal dialog, nothing could be clicked.
    else (video.closest("dialog[open]") ?? document.body).append(host);
    // Above everything in the page.
    host.showPopover(focused && focused !== video ? { source: focused } : {});
    clearInterval(watchTimer);
    watchTimer = setInterval(watch, WATCH_EVERY_MS);
  };

  const openMenu = async (): Promise<void> => {
    const video = shown;
    const source = video && videoSource(video);
    if (!source || busy) return;
    const key = keyOf(source);
    const mine = (menu = { key });
    clearTimeout(hideTimer);
    view.setMessage("");
    const isKept = list?.video === video && list.key === key && performance.now() - list.at < LIST_LASTS_MS;
    if (!isKept) {
      const answer = send({ type: "video_qualities", ...source }) as Promise<VideoRows | undefined>;
      list = { video, key, at: performance.now(), answer };
    }
    const { answer } = list!;
    view.showLoading(document.title || "Video");
    const rows = await answer;
    // Only a list is worth keeping. After a problem, the next click asks again.
    if (!rows?.rows?.length && list?.answer === answer) list = null;
    if (menu !== mine) return;
    // The page went on to another video in the meantime.
    if (key !== keyOf(videoSource(video))) return hide();
    const heading = document.title || "Video";
    if (rows?.rows?.length) view.showRows(rows, heading, /[?&]list=|\/playlist\b/i.test(location.href));
    else view.showProblem(rows?.error ? rows : { error: NO_ANSWER, again: true }, heading);
    if (root.activeElement) view.focusFirst();
  };

  const onOpener = (): void => {
    if (busy || !shown) return;
    if (menu) closeMenu();
    else void openMenu();
  };

  const onMain = async (): Promise<void> => {
    if (asked?.offer === "file") await save();
    else onOpener();
  };

  const onPick = async (choice: VideoPick & VideoExtras): Promise<void> => {
    // The list belongs to the video before. The person has to see the new one first.
    if (!shown || menu?.key !== keyOf(videoSource(shown))) return hide();
    await save(choice);
  };

  const save = async (choice?: VideoPick & VideoExtras): Promise<void> => {
    const source = shown && videoSource(shown);
    if (!source || busy) return;
    clearTimeout(resultTimer);
    resultTimer = undefined;
    setBusy(true);
    closeMenu();
    view.setMessage("Sending to Downdeck…");
    const answer = await send({ type: "video_save", ...source, ...(choice ? { choice } : {}) });
    if (isOffer(answer?.offer)) {
      // It is no plain file after all.
      setBusy(false);
      if (!shown) return;
      if (asked) asked.offer = answer.offer;
      view.setKind(false);
      return await openMenu();
    }
    const ok = answer?.ok === true;
    const text = typeof answer?.text === "string" && answer.text ? answer.text : ok ? "Sent to Downdeck" : NO_ANSWER;
    // After a success the button rests for a moment. A problem can be tried again at once, with a new list.
    if (!ok) {
      setBusy(false);
      list = null;
    }
    showResult(ok, text);
  };

  const onHideHere = async (): Promise<void> => {
    closeMenu();
    const answer = await send({ type: "video_mute_host" });
    asked = null;
    if (answer?.ok === true) hide();
    else showResult(false, NO_ANSWER);
  };

  const look = (event: PointerEvent): void => {
    const video = videoAt(event.clientX, event.clientY, event);
    if (video) {
      hideIn(REST_MS);
      void show(video);
    } else if (wanted) {
      wanted = null;
      hideIn(LEAVE_MS);
    }
  };
  const isOwn = (event: Event): boolean => event.composedPath().includes(host);

  const onMove = (event: PointerEvent): void => {
    if (!isReal(event) || event.timeStamp - lookedAt < LOOK_EVERY_MS) return;
    lookedAt = event.timeStamp;
    if (!menu && !isOwn(event)) look(event);
  };

  const onPointerDown = (event: PointerEvent): void => {
    if (!isReal(event) || isOwn(event)) return;
    if (menu) {
      closeMenu();
      hideIn(LEAVE_MS);
    } else if (event.pointerType === "touch") {
      // A finger does not move over the video first.
      look(event);
    }
  };

  const onFocus = (event: FocusEvent): void => {
    if (!isReal(event) || isOwn(event) || givingBack) return;
    const focused = event.composedPath()[0];
    // After a click on the player, the button must not stay on the picture.
    if (!(focused instanceof HTMLElement) || !focused.matches(":focus-visible")) return;
    if (menu && !overButton) closeMenu();
    const box = focused.getBoundingClientRect();
    const video = videoAt(box.left + box.width / 2, box.top + box.height / 2, event);
    if (video) {
      clearTimeout(hideTimer);
      void show(video, focused);
    } else if (wanted && !menu) {
      hide();
    }
  };

  /** Comes before the page, which could close its own dialog with the same key. */
  const onEscape = (event: KeyboardEvent): void => {
    if (event.key !== "Escape" || !menu) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    closeMenu();
  };

  // A click on the button must not reach the player or the page, which could pause the video or close it.
  for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "touchstart", "touchend", "focusin", "keydown", "keyup", "keypress"]) {
    root.addEventListener(type, (event) => event.stopPropagation());
  }
  root.addEventListener("keydown", (event) => {
    const { key, target } = event as KeyboardEvent;
    const isClosed = !menu && key === "ArrowDown" && target instanceof HTMLElement && target.hasAttribute("aria-expanded");
    if (isClosed) onOpener();
    if (isClosed || (menu && view.moveFocus(key))) event.preventDefault();
  });
  root.addEventListener("focusin", (event) => {
    const { relatedTarget } = event as FocusEvent;
    if (relatedTarget instanceof HTMLElement && !root.contains(relatedTarget)) cameFrom = relatedTarget;
  });
  host.addEventListener("pointerenter", () => {
    overButton = true;
    clearTimeout(hideTimer);
  });
  // Also when the pointer leaves the window, or the frame of a player, at this place.
  host.addEventListener("pointerleave", () => {
    overButton = false;
    hideIn(LEAVE_MS);
  });

  const ended = new AbortController();
  const passive = { capture: true, passive: true, signal: ended.signal };
  document.addEventListener("pointermove", onMove, passive);
  document.addEventListener("pointerdown", onPointerDown, passive);
  document.addEventListener("focusin", onFocus, passive);
  document.addEventListener("scroll", place, passive);
  // What goes to full screen later lies above the button.
  document.addEventListener("fullscreenchange", hide, passive);
  window.addEventListener("resize", place, passive);
  window.addEventListener("keydown", onEscape, { capture: true, signal: ended.signal });
  return () => {
    ended.abort();
    hide();
    clearTimeout(resultTimer);
  };
}
