/** A scrolling list whose rows all have the same height, below a header that stays in view. */
export interface ListView {
  scrollTop: number;
  viewportPx: number;
  headerPx: number;
  rowPx: number;
}

/** Rows above and below the visible part that are in the document as well. */
const OVERSCAN = 10;

/** The rows from `start` to before `end` belong in the document. */
export function rowWindow(view: ListView, count: number): { start: number; end: number } {
  const fitting = Math.ceil(Math.max(0, view.viewportPx - view.headerPx) / view.rowPx) + 1;
  // A list that got shorter is still scrolled to its old place until the browser corrects it.
  const last = Math.max(0, count - fitting);
  const first = Math.min(last, Math.max(0, Math.floor(view.scrollTop / view.rowPx)));
  return { start: Math.max(0, first - OVERSCAN), end: Math.min(count, first + fitting + OVERSCAN) };
}

/** Where to scroll so that the row is in view. `coveredPx` is what lies over the end of the list. */
export function scrollTopFor(index: number, view: ListView, coveredPx = 0): number {
  const top = index * view.rowPx;
  const room = view.viewportPx - view.headerPx - coveredPx;
  if (top < view.scrollTop) return top;
  return Math.max(view.scrollTop, top + view.rowPx - room);
}
