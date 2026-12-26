/** The registered script that notices Alt and a click (`entrypoints/skip-key.ts`). */
export const SKIP_SCRIPT_ID = "downdeck-skip-key";
export const SKIP_SCRIPT_FILE = "skip-key.js" as const;
export const SKIP_MESSAGE = "skip_next";

/** A server can take a while until it sends the file. */
const SKIP_LASTS_MS = 15_000;

/** Lets one download pass. It lives as long as the background page, which outlasts the time. */
export class SkipNext {
  #until = 0;

  arm(now = Date.now()): void {
    this.#until = now + SKIP_LASTS_MS;
  }

  /** Whether this download is left to the browser. The next one is not. */
  take(now = Date.now()): boolean {
    const skips = now < this.#until;
    this.#until = 0;
    return skips;
  }
}
