/** Where the button and its list go. Numbers only, so that this needs no page. */

const BUTTON_HEIGHT = 28;
const GAP = 4;
const EDGE = 8;
const PANEL_WIDTH = 280;
const PANEL_HEIGHT = 380;
/** With less room than this below the button, the list opens above it if there is more. */
const ENOUGH = 240;

export interface Size {
  width: number;
  height: number;
}
export type Side = "left" | "right";

export interface Spot {
  /** Distances from the edges of the window: from the bottom one when the list opens above the button. */
  offset: number;
  inset: number;
  panelUp: boolean;
  panelWidth: number;
  panelHeight: number;
  /** How far the list goes over the end of the button, so that it stays in the window. */
  panelShift: number;
}

/** `null` when too little of the video is in the window. */
export function placeButton(box: DOMRect, window: Size, side: Side): Spot | null {
  const room = BUTTON_HEIGHT + 2 * EDGE;
  if (box.bottom < room || box.top > window.height - room) return null;
  if (box.right < 2 * room || box.left > window.width - 2 * room) return null;
  const top = Math.max(EDGE, Math.min(window.height - BUTTON_HEIGHT - EDGE, box.top + EDGE));
  const inset = Math.max(EDGE, (side === "right" ? window.width - box.right : box.left) + EDGE);
  const above = top - GAP - EDGE;
  const below = window.height - top - BUTTON_HEIGHT - GAP - EDGE;
  const panelUp = below < ENOUGH && above > below;
  const panelWidth = Math.min(PANEL_WIDTH, window.width - 2 * EDGE);
  return {
    offset: panelUp ? window.height - top - BUTTON_HEIGHT : top,
    inset,
    panelUp,
    panelWidth,
    panelHeight: Math.min(PANEL_HEIGHT, panelUp ? above : below),
    panelShift: Math.max(0, inset + panelWidth + EDGE - window.width),
  };
}

/** The size without scroll bars. Old pages, and many players in frames, count it on the body. */
export function windowSize(): Size {
  const { compatMode, body, documentElement } = document;
  const { clientWidth: width, clientHeight: height } = compatMode === "BackCompat" && body ? body : documentElement;
  return { width, height };
}

/** The upper right corner of the video, or the left one where the player has its own buttons on the right. */
export function freeSide(box: DOMRect, own: Element): Side {
  if (!document.elementsFromPoint) return "right";
  const y = box.top + EDGE + BUTTON_HEIGHT / 2;
  const isTaken = (x: number) =>
    document.elementsFromPoint(x, y).some((element) => {
      const control = element.closest("button, a[href], input, [role='button']");
      // A link around the whole video is no button of the player.
      return control !== null && !own.contains(control) && control.getBoundingClientRect().width < box.width / 2;
    });
  const spots = [24, 64, 104];
  const right = spots.some((x) => isTaken(box.right - x));
  return right && !spots.some((x) => isTaken(box.left + x)) ? "left" : "right";
}
