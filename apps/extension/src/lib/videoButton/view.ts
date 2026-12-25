import type { VideoExtras, VideoRow, VideoRows } from "../videoOffer";
import { CSS } from "./css";
import type { Side, Spot } from "./place";

export const VIDEO_BUTTON_LABEL = "Download";

/** What the person can do. A click that the page has made reaches none of these. */
export interface ViewActions {
  main(): void;
  more(): void;
  pick(row: VideoRow, extras: VideoExtras): void;
  best(): void;
  again(): void;
  hideHere(): void;
}

const SVG_NS = "http://www.w3.org/2000/svg";
/** The symbol of `brand/BrandMark.svelte`. */
const SYMBOL = [
  "M22 10L60 30L98 10V25L60 45L22 25z",
  "M22 32L60 52L98 32V47L60 67L22 47z",
  "M22 54L60 74L98 54V69L60 89L22 69z",
  "M10 101.5a5.5 5.5 0 0 1 5.5-5.5h89a5.5 5.5 0 0 1 5.5 5.5v4a5.5 5.5 0 0 1-5.5 5.5h-89a5.5 5.5 0 0 1-5.5-5.5z",
];

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text) made.textContent = text;
  return made;
}

function icon(viewBox: string, size: number, paths: string[], attributes: Record<string, string>): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  const all = { viewBox, width: String(size), height: String(size), "aria-hidden": "true", ...attributes };
  for (const [name, value] of Object.entries(all)) svg.setAttribute(name, value);
  for (const d of paths) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}
const chevron = () =>
  icon("0 0 24 24", 14, ["M6 9l6 6 6-6"], { fill: "none", stroke: "currentColor", "stroke-width": "2.5", "stroke-linecap": "round", "stroke-linejoin": "round" });

export function formatDuration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const two = (n: number) => String(n).padStart(2, "0");
  const minutes = Math.floor(s / 60);
  return minutes >= 60 ? `${Math.floor(minutes / 60)}:${two(minutes % 60)}:${two(s % 60)}` : `${minutes}:${two(s % 60)}`;
}

/** The elements of the button, its list and its message. It decides nothing. */
export function createView(actions: ViewActions) {
  const host = document.createElement("div");
  host.popover = "manual";
  // Not the shadow of the popover itself: browsers would leave that out of the order of the Tab key.
  const inner = document.createElement("div");
  // Rules of the page for every `div` must not reach it.
  inner.style.cssText = "all: initial !important; display: block !important;";
  host.append(inner);
  let hostStyle: string | null = null;
  const innerStyle = inner.getAttribute("style");
  /** The page can reach these two elements. One that hides them wants a click on something unseen. */
  const isUnchanged = (): boolean =>
    host.getAttribute("style") === hostStyle && inner.getAttribute("style") === innerStyle && inner.parentNode === host;
  const isSeen = (): boolean =>
    isUnchanged() && inner.checkVisibility?.({ opacityProperty: true, visibilityProperty: true }) !== false;

  const button = (className: string, text: string, action: () => void): HTMLButtonElement => {
    const made = el("button", className, text);
    made.type = "button";
    made.addEventListener("click", (event) => {
      if (event.isTrusted && isSeen()) action();
    });
    return made;
  };
  const root = inner.attachShadow({ mode: "closed" });

  const main = button("main", "", actions.main);
  main.title = "Download this video with Downdeck";
  main.append(icon("0 0 120 120", 16, SYMBOL, { fill: "currentColor" }), el("span", "", VIDEO_BUTTON_LABEL));
  const mainChevron = chevron();
  main.append(mainChevron);
  const more = button("more", "", actions.more);
  more.setAttribute("aria-label", "More choices for this video");
  more.append(chevron());
  const bar = el("div", "bar");
  bar.append(main, more);

  const panel = el("div", "panel");
  panel.hidden = true;
  panel.tabIndex = -1;
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", "Download this video");
  const title = el("p", "title");
  const time = el("span", "time");
  const head = el("div", "head");
  head.append(title, time);
  const content = el("div");
  const subtitles = check("Subtitles");
  const thumbnail = check("Thumbnail");
  const playlist = check("Whole playlist");
  const extras = el("div", "extras");
  extras.append(subtitles.label, thumbnail.label, playlist.label);
  const scroll = el("div", "scroll");
  scroll.append(content, extras);
  const hideHere = button("hide", "Hide on this site", actions.hideHere);
  hideHere.title = "To show the button here again, open Downdeck in the toolbar of the browser";
  const foot = el("div", "foot");
  foot.append(hideHere);
  panel.append(head, scroll, foot);

  const toast = el("p", "toast");
  toast.setAttribute("role", "status");
  const box = el("div", "box");
  box.append(bar, panel, toast);
  const style = el("style");
  style.textContent = CSS;
  root.append(style, box);

  let placed = "";
  /** The button that opens the list: the small one beside a plain file, the big one otherwise. */
  let opener = main;
  const setOpen = (open: boolean) => {
    panel.hidden = !open;
    (opener === main ? more : main).removeAttribute("aria-expanded");
    opener.setAttribute("aria-expanded", String(open));
  };
  const fill = (heading: string, durationMs: number | undefined, ...children: HTMLElement[]) => {
    title.textContent = heading;
    title.title = heading;
    time.textContent = durationMs ? formatDuration(durationMs) : "";
    const hadFocus = panel.contains(root.activeElement);
    content.replaceChildren(...children);
    // What had the focus is gone.
    if (hadFocus && !panel.contains(root.activeElement)) panel.focus({ preventScroll: true });
  };
  const stops = () =>
    [...panel.querySelectorAll<HTMLElement>("button, input")].filter((element) => !element.closest("[hidden]"));

  return {
    host,
    root,

    /** A plain file starts with one click, and has its list behind a button of its own. */
    setKind(isFile: boolean): void {
      opener = isFile ? more : main;
      bar.classList.toggle("split", isFile);
      more.hidden = !isFile;
      mainChevron.toggleAttribute("hidden", isFile);
      if (!isFile) main.setAttribute("aria-haspopup", "dialog");
      else main.removeAttribute("aria-haspopup");
      more.setAttribute("aria-haspopup", "dialog");
      setOpen(!panel.hidden);
    },
    setBusy(busy: boolean): void {
      bar.classList.toggle("busy", busy);
      for (const element of [main, more]) element.setAttribute("aria-disabled", String(busy));
    },
    setMessage(text: string, tone: "" | "ok" | "err" = ""): void {
      toast.textContent = text;
      toast.className = `toast ${tone}`.trim();
    },
    place(spot: Spot, side: Side): void {
      const edge = spot.panelUp ? "bottom" : "top";
      const css = `all: initial !important; position: fixed !important; ${edge}: ${spot.offset}px !important; ${side}: ${spot.inset}px !important;`;
      // Many pages listen to changes of their elements.
      if (css !== placed || !isUnchanged()) {
        host.style.cssText = placed = css;
        hostStyle = host.getAttribute("style");
      }
      box.classList.toggle("left", side === "left");
      box.classList.toggle("up", spot.panelUp);
      panel.style.cssText = `width: ${spot.panelWidth}px; max-height: ${spot.panelHeight}px; margin-${side}: ${-spot.panelShift}px;`;
    },

    showLoading(heading: string): void {
      extras.hidden = true;
      const note = el("p", "note");
      note.append(el("span", "spin"), "Looking for qualities…");
      fill(heading, undefined, note);
      setOpen(true);
    },
    showRows(list: VideoRows, heading: string, isPlaylist: boolean): void {
      extras.hidden = !list.rows.some(({ pick }) => pick.kind === "media");
      playlist.label.hidden = !isPlaylist;
      if (!isPlaylist) playlist.input.checked = false;
      const rows = el("div", "rows");
      rows.setAttribute("role", "group");
      rows.setAttribute("aria-label", "Qualities");
      for (const row of list.rows) {
        const made = button("row", "", () =>
          actions.pick(
            row,
            row.pick.kind === "media"
              ? {
                  ...(subtitles.input.checked ? { embedSubtitles: true } : {}),
                  ...(thumbnail.input.checked ? { embedThumbnail: true } : {}),
                  ...(playlist.input.checked ? { allowPlaylist: true } : {}),
                }
              : {},
          ),
        );
        const label = el("span", "label", row.label);
        label.title = row.label;
        made.append(label, el("span", "format", row.format), el("span", "size", row.size));
        rows.append(made);
      }
      fill(list.title ?? heading, list.durationMs, rows, ...(list.hint ? [el("p", "note", list.hint)] : []));
      setOpen(true);
    },
    showProblem(list: Omit<VideoRows, "rows">, heading: string): void {
      extras.hidden = true;
      const note = el("p", "note problem", list.error);
      note.setAttribute("role", "alert");
      const buttons = el("div", "actions");
      if (list.again) buttons.append(button("action", "Try again", actions.again));
      if (list.best) buttons.append(button("action", "Download best quality", actions.best));
      fill(list.title ?? heading, list.durationMs, note, ...(buttons.childElementCount > 0 ? [buttons] : []));
      setOpen(true);
    },
    close(): void {
      if (panel.contains(root.activeElement)) opener.focus({ preventScroll: true });
      setOpen(false);
      content.replaceChildren();
    },

    /** The first row, or the first button of a problem. */
    focusFirst(): void {
      (stops()[0] ?? panel).focus({ preventScroll: true });
    },
    /** Moves the focus in the list, from the last one to the first and back. */
    moveFocus(key: string): boolean {
      const all = stops();
      const at = all.indexOf(root.activeElement as HTMLElement);
      const to = { ArrowDown: at + 1, ArrowUp: at < 0 ? all.length - 1 : at - 1, Home: 0, End: all.length - 1 }[key];
      if (to === undefined || all.length === 0) return false;
      all[(to + all.length) % all.length]!.focus({ preventScroll: true });
      return true;
    },
  };
}

function check(text: string): { label: HTMLLabelElement; input: HTMLInputElement } {
  const label = el("label");
  const input = el("input");
  input.type = "checkbox";
  label.append(input, el("span", "", text));
  return { label, input };
}
