import type { Action } from "svelte/action";

export interface FocusTrapOptions {
  /** Runs for `Escape`, but only in the dialog on top. */
  onEscape?: (() => void) | undefined;
}

interface Trap {
  node: HTMLElement;
  options: FocusTrapOptions;
  /** Had the focus before; gets it back. */
  previous: HTMLElement | null;
}

const FOCUSABLE = `:is(${[
  "a[href]",
  "button:not(:disabled)",
  'input:not(:disabled):not([type="hidden"])',
  "select:not(:disabled)",
  "textarea:not(:disabled)",
  "summary",
  '[tabindex]:not([tabindex="-1"])',
].join(",")})`;

/** Open dialogs, the one on top last. Only that one reacts to the keyboard. */
const open: Trap[] = [];

/** How many dialogs are open. Global shortcuts wait while there are any. */
export const openDialogs = (): number => open.length;

function isShown(el: HTMLElement): boolean {
  const closed = el.closest("details:not([open])");
  if (closed && !(el.tagName === "SUMMARY" && el.parentElement === closed)) return false;
  return !el.closest("[hidden]") && (el.checkVisibility?.() ?? true);
}

function focusables(node: HTMLElement): HTMLElement[] {
  return [...node.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(isShown);
}

function focusFirst(node: HTMLElement): void {
  const wanted = node.querySelector<HTMLElement>("[data-autofocus]");
  (wanted ?? focusables(node)[0] ?? node).focus();
}

function onKeydown(e: KeyboardEvent): void {
  const top = open.at(-1);
  if (!top || e.isComposing) return;
  if (e.key === "Escape" && top.options.onEscape) {
    e.preventDefault();
    // One key press closes one dialog.
    e.stopImmediatePropagation();
    top.options.onEscape();
  } else if (e.key === "Tab") {
    const list = focusables(top.node);
    const first = list[0];
    const last = list.at(-1);
    const active = document.activeElement;
    if (!first || !last || !top.node.contains(active)) {
      e.preventDefault();
      focusFirst(top.node);
    } else if (e.shiftKey ? active === first || active === top.node : active === last) {
      e.preventDefault();
      (e.shiftKey ? last : first).focus();
    }
  }
}

function onFocusin(e: FocusEvent): void {
  const top = open.at(-1);
  if (top && e.target instanceof Node && !top.node.contains(e.target)) focusFirst(top.node);
}

/** Back to where the user was; a control that is gone is replaced by `[data-focus-fallback]`. */
function restore(previous: HTMLElement | null): void {
  const usable = previous?.isConnected && previous !== document.body && isShown(previous);
  const target = usable ? previous : document.querySelector<HTMLElement>("[data-focus-fallback]");
  target?.focus();
}

/**
 * Keeps the keyboard focus inside a dialog while it is shown. `Tab` and `Shift+Tab` go round. The
 * focus starts at `[data-autofocus]` or the first control, and goes back when the dialog closes.
 */
export const focusTrap: Action<HTMLElement, FocusTrapOptions | undefined> = (node, options) => {
  const active = document.activeElement;
  const trap: Trap = {
    node,
    options: options ?? {},
    previous: active instanceof HTMLElement ? active : null,
  };
  if (open.length === 0) {
    window.addEventListener("keydown", onKeydown, true);
    document.addEventListener("focusin", onFocusin);
  }
  open.push(trap);
  focusFirst(node);

  return {
    update(next) {
      trap.options = next ?? {};
    },
    destroy() {
      const wasOnTop = open.at(-1) === trap;
      open.splice(open.indexOf(trap), 1);
      // A dialog that was opened from this one now goes back to where this one came from.
      for (const other of open) {
        if (other.previous && node.contains(other.previous)) other.previous = trap.previous;
      }
      if (open.length === 0) {
        window.removeEventListener("keydown", onKeydown, true);
        document.removeEventListener("focusin", onFocusin);
      }
      if (wasOnTop) restore(trap.previous);
    },
  };
};
