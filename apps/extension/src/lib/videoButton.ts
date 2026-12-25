/**
 * IDM-style floating video download pill & in-page quality dropdown.
 * Runs in an isolated closed shadow root inside a Top-Layer popover so page styles never leak in
 * and page scripts cannot inspect or forge clicks.
 */
export interface VideoQualityOption {
  id: string;
  label: string;
  badge?: string;
  format: string;
  sizeText?: string;
  audioOnly?: boolean;
  kind: "file" | "stream" | "media";
  streamUrl?: string;
  variantId?: number;
  audioId?: number;
  formatSelector?: string;
}

export interface VideoQualitiesReply {
  title?: string;
  durationMs?: number;
  drm?: boolean;
  error?: string;
  choices?: VideoQualityOption[];
}

export type AskBackground = (message: {
  type: "video_offer" | "video_qualities" | "video_save" | "video_mute_host";
  src?: string;
  choice?: {
    kind: "file" | "stream" | "media";
    streamUrl?: string;
    variantId?: number;
    audioId?: number;
    formatSelector?: string;
    label?: string;
    embedSubtitles?: boolean;
    embedThumbnail?: boolean;
    allowPlaylist?: boolean;
  };
}) => Promise<Record<string, unknown> | undefined>;

export const VIDEO_BUTTON_LABEL = "Download video";
const MIN_WIDTH = 200;
const MIN_HEIGHT = 112;
const LOOK_EVERY_MS = 100;
/** A video that has nothing to load yet may get its stream when it starts to play. */
const ASK_AGAIN_MS = 2_000;
/** How long the pill stays while the pointer rests on the video. */
const REST_MS = 3_000;
const LEAVE_MS = 400;
const RESULT_MS = 3_000;
const SVG_NS = "http://www.w3.org/2000/svg";

/* Self-contained design tokens: no extension stylesheet reaches into a page. */
const CSS = `
:host {
  display: flex !important;
  flex-direction: column !important;
  align-items: flex-end !important;
  gap: 6px !important;
  font-family: system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  color: #0b1220;
}
* { box-sizing: border-box; }
.pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 12px;
  margin: 0;
  border: 1px solid rgba(255, 255, 255, 0.18);
  border-radius: 6px;
  background: #1f5fd1;
  color: #ffffff;
  font: 600 12.5px/1 system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  letter-spacing: -0.01em;
  white-space: nowrap;
  cursor: pointer;
  box-shadow: 0 4px 14px rgba(11, 18, 32, 0.28), 0 1px 2px rgba(11, 18, 32, 0.16);
  transition: background-color 110ms ease, transform 100ms ease;
}
.pill:hover { background: #184db0; }
.pill:active { transform: translateY(0.5px); }
.pill[aria-disabled="true"] { opacity: 0.72; cursor: default; }
.pill:focus-visible, .opt:focus-visible, .close:focus-visible, .fallback:focus-visible {
  outline: 2px solid #60a5fa;
  outline-offset: 2px;
}
.pill svg { flex-shrink: 0; }
.chev { opacity: 0.85; transition: transform 140ms ease; }
.pill[aria-expanded="true"] .chev { transform: rotate(180deg); }

.toast {
  margin: 0;
  padding: 6px 11px;
  border: 1px solid rgba(15, 23, 42, 0.14);
  border-radius: 8px;
  background: #ffffff;
  color: #0f172a;
  font: 500 12px/1.35 system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  box-shadow: 0 6px 20px rgba(0, 0, 0, 0.22);
  max-width: 290px;
}
.toast:empty { display: none; }
.toast[data-tone="ok"] { border-color: rgba(22, 163, 74, 0.35); color: #15803d; }
.toast[data-tone="err"] { border-color: rgba(220, 38, 38, 0.35); color: #b91c1c; }

.panel {
  width: 288px;
  max-height: 360px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  border: 1px solid rgba(15, 23, 42, 0.14);
  border-radius: 10px;
  background: #ffffff;
  color: #0f172a;
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.28), 0 2px 6px rgba(0, 0, 0, 0.12);
}
.panel[hidden] { display: none; }

.head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 12px 9px;
  border-bottom: 1px solid rgba(15, 23, 42, 0.08);
}
.meta { min-width: 0; flex: 1; }
.title {
  margin: 0;
  font: 600 12.5px/1.3 system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  color: #0f172a;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sub {
  margin: 2px 0 0;
  font: 500 11px/1.2 system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  color: #64748b;
}
.close {
  flex-shrink: 0;
  width: 22px;
  height: 22px;
  padding: 0;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: #64748b;
  font: 600 15px/1 system-ui, sans-serif;
  cursor: pointer;
  display: grid;
  place-items: center;
}
.close:hover { background: rgba(15, 23, 42, 0.07); color: #0f172a; }

.body {
  padding: 6px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.loading {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 14px 10px;
  font: 500 12px/1.3 system-ui, sans-serif;
  color: #475569;
}
.spin {
  width: 14px;
  height: 14px;
  border: 2px solid rgba(37, 99, 235, 0.22);
  border-top-color: #2563eb;
  border-radius: 50%;
  animation: dd-spin 0.7s linear infinite;
  flex-shrink: 0;
}
@keyframes dd-spin { to { transform: rotate(360deg); } }

.divider {
  height: 1px;
  margin: 4px 6px;
  background: rgba(15, 23, 42, 0.08);
}

.opt {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: #0f172a;
  font: 500 12.5px/1.2 system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", Roboto, sans-serif;
  cursor: pointer;
  text-align: left;
  transition: background 100ms ease;
}
.opt:hover:not(:disabled) { background: rgba(37, 99, 235, 0.1); }
.opt:disabled { opacity: 0.55; cursor: default; }
.opt-left { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
.opt-label { font-weight: 600; color: inherit; }
.badge {
  display: inline-block;
  padding: 1.5px 5px;
  border-radius: 4px;
  font: 700 9.5px/1.2 system-ui, sans-serif;
  letter-spacing: 0.03em;
  background: rgba(37, 99, 235, 0.12);
  color: #1d4ed8;
}
.badge[data-kind="4k"] { background: rgba(147, 51, 234, 0.14); color: #7e22ce; }
.badge[data-kind="audio"] { background: rgba(16, 185, 129, 0.14); color: #047857; }
.opt-right {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font: 500 11.5px/1 system-ui, sans-serif;
  color: #64748b;
  white-space: nowrap;
}
.fmt {
  padding: 2px 5px;
  border-radius: 4px;
  background: rgba(15, 23, 42, 0.06);
  font-weight: 600;
  font-size: 10.5px;
}

.msg {
  margin: 0;
  padding: 10px 10px 8px;
  font: 500 12px/1.4 system-ui, sans-serif;
  color: #b91c1c;
}
.fallback {
  margin: 0 6px 6px;
  padding: 7px 10px;
  border: 1px solid rgba(37, 99, 235, 0.35);
  border-radius: 7px;
  background: rgba(37, 99, 235, 0.08);
  color: #1d4ed8;
  font: 600 12px/1.2 system-ui, sans-serif;
  cursor: pointer;
}
.fallback:hover { background: rgba(37, 99, 235, 0.15); }
.opts-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
  padding: 8px 12px;
  border-top: 1px solid rgba(15, 23, 42, 0.08);
  background: #f5f8ff;
  font: 500 11px/1 system-ui, sans-serif;
  color: #33415c;
}
.opts-bar[hidden] { display: none; }
.opt-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  user-select: none;
}
.opt-check input {
  accent-color: #1f5fd1;
  width: 13px;
  height: 13px;
  margin: 0;
  cursor: pointer;
}
.mute-site {
  margin-left: auto;
  padding: 2px 6px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: #52607a;
  font: 500 10.5px/1 system-ui, sans-serif;
  cursor: pointer;
}
.mute-site:hover {
  background: rgba(11, 18, 32, 0.08);
  color: #0b1220;
}

@media (prefers-color-scheme: dark) {
  .pill {
    border-color: rgba(110, 164, 255, 0.3);
    background: #1f5fd1;
    color: #ffffff;
  }
  .pill:hover { background: #3b7be8; }
  .toast {
    border-color: #2d4268;
    background: #111b2e;
    color: #f1f5fd;
  }
  .toast[data-tone="ok"] { border-color: #3dd69f; color: #3dd69f; }
  .toast[data-tone="err"] { border-color: #ff7b72; color: #ff7b72; }
  .panel {
    border-color: #2d4268;
    background: #111b2e;
    color: #f1f5fd;
  }
  .head { border-bottom-color: #1f2f4d; }
  .title { color: #f1f5fd; }
  .sub { color: #8ea4c4; }
  .close { color: #8ea4c4; }
  .close:hover { background: #1e2c45; color: #f1f5fd; }
  .loading { color: #c3d2ec; }
  .spin { border-color: rgba(110, 164, 255, 0.24); border-top-color: #6ea4ff; }
  .divider { background: #1f2f4d; }
  .opt { color: #f1f5fd; }
  .opt:hover:not(:disabled) { background: #19325c; }
  .badge { background: #162b4d; color: #6ea4ff; }
  .badge[data-kind="4k"] { background: #19325c; color: #8ab6ff; }
  .badge[data-kind="audio"] { background: #10322b; color: #3dd69f; }
  .opt-right { color: #8ea4c4; }
  .fmt { background: #162238; color: #c3d2ec; }
  .msg { color: #ff7b72; }
  .fallback {
    border-color: #2d4268;
    background: #162b4d;
    color: #6ea4ff;
  }
  .fallback:hover { background: #19325c; }
  .opts-bar {
    border-top-color: #1f2f4d;
    background: #0b1220;
    color: #c3d2ec;
  }
  .opt-check input { accent-color: #6ea4ff; }
  .mute-site { color: #8ea4c4; }
  .mute-site:hover { background: #1e2c45; color: #f1f5fd; }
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

function makeSvg(paths: string[], cls?: string): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("width", "13");
  svg.setAttribute("height", "13");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2.4");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  if (cls) svg.setAttribute("class", cls);
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

function formatDuration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const two = (n: number) => String(n).padStart(2, "0");
  return s >= 3600
    ? `${Math.floor(s / 3600)}:${two(Math.floor((s % 3600) / 60))}:${two(s % 60)}`
    : `${Math.floor(s / 60)}:${two(s % 60)}`;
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
  button.className = "pill";
  button.setAttribute("aria-expanded", "false");
  const dlIcon = makeSvg(["M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4", "M7 10l5 5 5-5", "M12 15V3"]);
  const labelSpan = document.createElement("span");
  labelSpan.textContent = VIDEO_BUTTON_LABEL;
  const chevIcon = makeSvg(["M6 9l6 6 6-6"], "chev");
  button.append(dlIcon, labelSpan, chevIcon);

  const panel = document.createElement("div");
  panel.className = "panel";
  panel.hidden = true;
  panel.setAttribute("role", "menu");
  panel.setAttribute("aria-label", "Video quality options");

  const head = document.createElement("div");
  head.className = "head";
  const meta = document.createElement("div");
  meta.className = "meta";
  const titleEl = document.createElement("p");
  titleEl.className = "title";
  const subEl = document.createElement("p");
  subEl.className = "sub";
  meta.append(titleEl, subEl);
  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "close";
  closeBtn.setAttribute("aria-label", "Close");
  closeBtn.textContent = "×";
  head.append(meta, closeBtn);

  const body = document.createElement("div");
  body.className = "body";

  const optsBar = document.createElement("div");
  optsBar.className = "opts-bar";
  optsBar.hidden = true;
  const makeCheck = (text: string) => {
    const lbl = document.createElement("label");
    lbl.className = "opt-check";
    const inp = document.createElement("input");
    inp.type = "checkbox";
    const span = document.createElement("span");
    span.textContent = text;
    lbl.append(inp, span);
    return { lbl, inp };
  };
  const subOpt = makeCheck("Subtitles");
  const thumbOpt = makeCheck("Thumbnail");
  const playlistOpt = makeCheck("Full playlist");
  const muteBtn = document.createElement("button");
  muteBtn.type = "button";
  muteBtn.className = "mute-site";
  muteBtn.textContent = "Hide on this site";
  muteBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    if (!e.isTrusted) return;
    void ask({ type: "video_mute_host" }).catch(() => undefined);
    asked = null;
    hide();
  });
  optsBar.append(subOpt.lbl, thumbOpt.lbl, playlistOpt.lbl, muteBtn);

  panel.append(head, body, optsBar);

  const result = document.createElement("p");
  result.className = "toast";
  result.setAttribute("role", "status");

  root.append(style, button, panel, result);

  /** The video below the pointer or the focus, and the one that has the button. */
  let wanted: HTMLVideoElement | null = null;
  let shown: HTMLVideoElement | null = null;
  /** What had the keyboard focus when the button got its place in the order of the Tab key. */
  let follows: HTMLElement | undefined;
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  let lookedAt = -Infinity;
  let asked: {
    video: HTMLVideoElement;
    src?: string;
    page: string;
    at: number;
    offer: "file" | "choose" | "media" | null;
  } | null = null;
  let saving = false;
  let overWidget = false;
  let menuOpen = false;
  let qualityReq = 0;

  const closeMenu = (): void => {
    menuOpen = false;
    panel.hidden = true;
    optsBar.hidden = true;
    button.setAttribute("aria-expanded", "false");
    body.replaceChildren();
  };

  const setToast = (text: string, tone?: "ok" | "err"): void => {
    result.textContent = text;
    if (tone) result.dataset.tone = tone;
    else delete result.dataset.tone;
  };

  const hide = (): void => {
    clearTimeout(hideTimer);
    wanted = null;
    shown = null;
    overWidget = false;
    closeMenu();
    setToast("");
    host.remove();
  };

  const hideIn = (ms: number): void => {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      // Stays open while saving, while the dropdown is open, while hovering, or for keyboard focus.
      if (saving || menuOpen || overWidget || button.matches(":focus-visible")) hideIn(ms);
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
    const top = Math.max(8, Math.min(clientHeight - 48, box.top + 8));
    const right = Math.max(8, Math.min(clientWidth - 160, clientWidth - box.right + 8));
    host.style.cssText = `all: initial !important; position: fixed !important; top: ${top}px !important; right: ${right}px !important;`;
  };

  /** `focused`: the element with the keyboard focus, after which the Tab key must reach the button. */
  const show = async (video: HTMLVideoElement, focused?: HTMLElement): Promise<void> => {
    const request = videoSource(video);
    wanted = video;
    if (!request) {
      if (shown && !menuOpen) hide();
      return;
    }
    const page = location.href;
    const known =
      asked?.video === video && asked.src === request.src && asked.page === page ? asked : null;
    if (!known?.offer) {
      const now = performance.now();
      if (known && now - known.at < ASK_AGAIN_MS) return;
      const mine: NonNullable<typeof asked> = {
        video,
        src: request.src,
        page,
        at: now,
        offer: null,
      };
      asked = mine;
      const reply = await ask({ type: "video_offer", ...request }).catch(() => undefined);
      const kind = reply?.offer;
      mine.offer = kind === "file" || kind === "choose" || kind === "media" ? kind : null;
      // The pointer has left, or is on another video by now.
      if (wanted !== video) return;
      if (!mine.offer) {
        if (shown && !menuOpen) hide();
        return;
      }
    }
    const currentOffer = asked?.offer ?? null;
    chevIcon.style.display = currentOffer === "file" ? "none" : "";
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

  const save = async (video: HTMLVideoElement, choice?: VideoQualityOption): Promise<void> => {
    const source = videoSource(video);
    if (!source || saving) return;
    saving = true;
    button.setAttribute("aria-disabled", "true");
    closeMenu();
    setToast(choice ? `Starting ${choice.label}…` : "Sending…");
    const reply = await ask({
      type: "video_save",
      ...source,
      ...(choice
        ? {
            choice: {
              kind: choice.kind,
              ...(choice.streamUrl ? { streamUrl: choice.streamUrl } : {}),
              ...(choice.variantId !== undefined ? { variantId: choice.variantId } : {}),
              ...(choice.audioId !== undefined ? { audioId: choice.audioId } : {}),
              ...(choice.formatSelector ? { formatSelector: choice.formatSelector } : {}),
              label: choice.label,
              ...(choice.kind === "media" && subOpt.inp.checked ? { embedSubtitles: true } : {}),
              ...(choice.kind === "media" && thumbOpt.inp.checked ? { embedThumbnail: true } : {}),
              ...(choice.kind === "media" && playlistOpt.inp.checked ? { allowPlaylist: true } : {}),
            },
          }
        : {}),
    }).catch(() => undefined);
    saving = false;
    button.removeAttribute("aria-disabled");
    const text = typeof reply?.text === "string" ? reply.text : "";
    const ok = reply?.ok === true || text.startsWith("Sent") || text.startsWith("Downloading");
    setToast(text, text ? (ok ? "ok" : "err") : undefined);
    // Re-check next time in case the button was switched off or streams changed.
    asked = null;
    hideIn(RESULT_MS);
  };

  const renderLoading = (): void => {
    titleEl.textContent = document.title || "Video";
    subEl.textContent = "Checking available qualities…";
    body.replaceChildren();
    const row = document.createElement("div");
    row.className = "loading";
    const spin = document.createElement("span");
    spin.className = "spin";
    const txt = document.createElement("span");
    txt.textContent = "Loading video qualities…";
    row.append(spin, txt);
    body.append(row);
  };

  const renderChoices = (video: HTMLVideoElement, reply: VideoQualitiesReply | undefined): void => {
    titleEl.textContent = reply?.title || document.title || "Video";
    const dur = typeof reply?.durationMs === "number" && reply.durationMs > 0
      ? `${formatDuration(reply.durationMs)} · `
      : "";
    body.replaceChildren();

    if (reply?.drm) {
      subEl.textContent = "Protected video";
      const p = document.createElement("p");
      p.className = "msg";
      p.textContent = "DRM-protected videos cannot be downloaded.";
      body.append(p);
      return;
    }

    const choices = Array.isArray(reply?.choices) ? reply.choices : [];
    if (choices.length === 0) {
      subEl.textContent = "Unavailable";
      const p = document.createElement("p");
      p.className = "msg";
      p.textContent = reply?.error || "Could not read video qualities.";
      body.append(p);
      // Offer a 1-click best-quality fallback unless the error specifically tells them to install yt-dlp or update.
      if (!reply?.error?.includes("Install yt-dlp") && !reply?.error?.includes("Update")) {
        const fb = document.createElement("button");
        fb.type = "button";
        fb.className = "fallback";
        fb.textContent = "Download best quality";
        fb.addEventListener("click", (e) => {
          e.stopPropagation();
          if (e.isTrusted) void save(video);
        });
        body.append(fb);
      }
      return;
    }

    subEl.textContent = `${dur}Select quality to download`;
    const isMedia = choices.some((c) => c.kind === "media");
    optsBar.hidden = !isMedia;
    playlistOpt.lbl.hidden = !/[?&]list=|\/playlist\b/i.test(location.href);
    if (playlistOpt.lbl.hidden) playlistOpt.inp.checked = false;
    let addedAudioDivider = false;
    for (const opt of choices) {
      if (opt.audioOnly && !addedAudioDivider && choices.some((c) => !c.audioOnly)) {
        addedAudioDivider = true;
        const div = document.createElement("div");
        div.className = "divider";
        body.append(div);
      }
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "opt";
      btn.setAttribute("role", "menuitem");

      const left = document.createElement("span");
      left.className = "opt-left";
      const lbl = document.createElement("span");
      lbl.className = "opt-label";
      lbl.textContent = opt.label;
      left.append(lbl);
      if (opt.badge) {
        const badge = document.createElement("span");
        badge.className = "badge";
        if (opt.badge === "4K") badge.dataset.kind = "4k";
        else if (opt.audioOnly) badge.dataset.kind = "audio";
        badge.textContent = opt.badge;
        left.append(badge);
      }

      const right = document.createElement("span");
      right.className = "opt-right";
      if (opt.sizeText) {
        const sz = document.createElement("span");
        sz.textContent = opt.sizeText;
        right.append(sz);
      }
      const fmt = document.createElement("span");
      fmt.className = "fmt";
      fmt.textContent = opt.format;
      right.append(fmt);

      btn.append(left, right);
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        if (e.isTrusted) void save(video, opt);
      });
      body.append(btn);
    }
  };

  const openMenu = async (video: HTMLVideoElement): Promise<void> => {
    const source = videoSource(video);
    if (!source || saving) return;
    menuOpen = true;
    clearTimeout(hideTimer);
    setToast("");
    panel.hidden = false;
    button.setAttribute("aria-expanded", "true");
    renderLoading();
    const mine = ++qualityReq;
    const raw = await ask({ type: "video_qualities", ...source }).catch(() => undefined);
    if (mine !== qualityReq || !menuOpen || shown !== video) return;
    renderChoices(video, raw as VideoQualitiesReply | undefined);
  };

  const onMove = (event: PointerEvent): void => {
    if (event.timeStamp - lookedAt < LOOK_EVERY_MS) return;
    lookedAt = event.timeStamp;
    if (event.target === inner || event.composedPath().includes(host)) {
      overWidget = true;
      clearTimeout(hideTimer);
      return;
    }
    overWidget = false;
    if (menuOpen) return;
    const video = videoAt(event.clientX, event.clientY, event);
    if (video) {
      hideIn(REST_MS);
      void show(video);
    } else if (wanted) {
      wanted = null;
      hideIn(LEAVE_MS);
    }
  };

  const onPointerDown = (event: PointerEvent): void => {
    if (menuOpen && !event.composedPath().includes(host)) {
      closeMenu();
      hideIn(LEAVE_MS);
    }
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.key === "Escape" && menuOpen) {
      closeMenu();
      button.focus();
    }
  };

  const onFocus = (event: FocusEvent): void => {
    if (event.target === inner || event.composedPath().includes(host)) return;
    const focused = event.composedPath()[0];
    // After a click on the player, the button must not stay on the picture.
    if (!(focused instanceof HTMLElement) || !focused.matches(":focus-visible")) return;
    const box = focused.getBoundingClientRect();
    const video = videoAt(box.left + box.width / 2, box.top + box.height / 2, event);
    if (video) {
      clearTimeout(hideTimer);
      void show(video, focused);
    } else if (wanted && !menuOpen) {
      hide();
    }
  };

  button.addEventListener("click", (event) => {
    event.stopPropagation();
    // Only a real click or key press, never one that the page has made.
    if (!event.isTrusted || !shown || saving) return;
    if (asked?.offer === "file") {
      void save(shown);
    } else if (menuOpen) {
      closeMenu();
    } else {
      void openMenu(shown);
    }
  });

  closeBtn.addEventListener("click", (event) => {
    event.stopPropagation();
    if (event.isTrusted) {
      closeMenu();
      hideIn(REST_MS);
    }
  });

  // The shortcuts of a player would take the space bar away.
  for (const type of ["keydown", "keyup"] as const) {
    root.addEventListener(type, (e) => {
      if (type === "keydown" && (e as KeyboardEvent).key === "Escape" && menuOpen) {
        closeMenu();
        button.focus();
      }
      e.stopPropagation();
    });
  }

  const passive = { capture: true, passive: true } as const;
  document.addEventListener("pointermove", onMove, passive);
  document.addEventListener("pointerdown", onPointerDown, passive);
  document.addEventListener("keydown", onKeyDown, true);
  document.addEventListener("focusin", onFocus, passive);
  document.addEventListener("scroll", place, passive);
  window.addEventListener("resize", place);
  return () => {
    hide();
    document.removeEventListener("pointermove", onMove, passive);
    document.removeEventListener("pointerdown", onPointerDown, passive);
    document.removeEventListener("keydown", onKeyDown, true);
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
