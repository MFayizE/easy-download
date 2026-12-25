import { messageOf } from "./errors";
import type { Preferences } from "./preferences.svelte";

export type Tone = "info" | "ok" | "err";

export interface Toast {
  id: number;
  message: string;
  tone: Tone;
  /** A button for what the user may want to do next. */
  action?: ToastAction | undefined;
}

export interface ToastAction {
  label: string;
  run: () => void;
}

const TOAST_MS = 5000;
/** Time to read the message and to reach its button. */
const ACTION_TOAST_MS = 12_000;
const MAX_TOASTS = 3;

/** Short messages for the user: visible ones, and ones for screen readers only. */
export class Notices {
  toasts = $state<Toast[]>([]);
  /** Text of the polite live region. */
  announcement = $state("");
  #prefs: Preferences;
  #timers: Record<number, ReturnType<typeof setTimeout>> = {};
  #lastId = 0;
  #announcedAt = 0;

  constructor(prefs: Preferences) {
    this.#prefs = prefs;
  }

  /** The answer to something that the user did. Shown in silent mode too. */
  show(message: string, tone: Tone = "info", action?: ToastAction): void {
    const id = ++this.#lastId;
    const ms = action ? ACTION_TOAST_MS : TOAST_MS;
    this.#timers[id] = setTimeout(() => this.dismiss(id), ms);
    this.toasts = [...this.toasts, { id, message, tone, action }];
    const oldest = this.toasts[0];
    if (this.toasts.length > MAX_TOASTS && oldest) this.dismiss(oldest.id);
  }

  /** News from the daemon. Not shown in silent mode. */
  notify(message: string, tone: Tone = "info", action?: ToastAction): void {
    if (!this.#prefs.silentMode) this.show(message, tone, action);
  }

  dismiss(id: number): void {
    clearTimeout(this.#timers[id]);
    delete this.#timers[id];
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  dismissAll(): void {
    for (const { id } of this.toasts) this.dismiss(id);
  }

  /** Waits for an action of the user, and shows the reason if it fails. */
  async attempt<T>(action: Promise<T>, fallback: string): Promise<T | null> {
    try {
      return await action;
    } catch (err) {
      this.show(messageOf(err, fallback), "err");
      return null;
    }
  }

  async copy(text: string, done: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      this.show(done, "ok");
    } catch {
      this.show("Clipboard unavailable.", "err");
    }
  }

  /** At most one per second, because a screen reader reads all of them. */
  announce(message: string): void {
    const now = Date.now();
    if (now - this.#announcedAt < 1000) return;
    this.#announcedAt = now;
    this.announcement = message;
  }
}
