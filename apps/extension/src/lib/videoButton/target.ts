/** Finds the video that the person means, and what to ask for it. */

const MIN_WIDTH = 200;
const MIN_HEIGHT = 112;

/** An address, nothing for a video that the page feeds itself, or `null` for no button. */
export function videoSource(video: HTMLVideoElement): { src?: string } | null {
  if (video.mediaKeys) return null;
  const { srcObject } = video;
  // A camera or a call.
  if (srcObject && "getTracks" in srcObject) return null;
  const src = video.currentSrc || video.src;
  if (/^https?:/i.test(src)) return { src };
  return srcObject || src.startsWith("blob:") ? {} : null;
}

/** The place of a video that is there and big enough, or `null`. */
export function videoBox(video: HTMLVideoElement): DOMRect | null {
  const box = video.getBoundingClientRect();
  if (!video.isConnected || box.width < MIN_WIDTH || box.height < MIN_HEIGHT) return null;
  return video.checkVisibility?.({ visibilityProperty: true }) === false ? null : box;
}

/** Players lay their controls over the video, so the target of an event is mostly something else. */
export function videoAt(x: number, y: number, event: Event): HTMLVideoElement | undefined {
  const roots = event.composedPath().filter((node) => node instanceof ShadowRoot);
  // The browser keeps the first list up to date by itself, so a page without videos costs nothing.
  const all = [...document.getElementsByTagName("video"), ...roots.flatMap((root) => [...root.querySelectorAll("video")])];
  const here = all.filter((video) => {
    const box = videoBox(video);
    return box && x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
  });
  return here.find((video) => !video.paused) ?? here[0];
}
