import { messageOf } from "./errors";

/** One form or list of the settings: whether it is working, and what came of it. */
export class Task {
  busy = $state(false);
  error = $state<string | null>(null);
  notice = $state<string | null>(null);

  /** Runs `action` and shows the text that it returns, or why it failed. */
  async run(failed: string, action: () => Promise<string | void>): Promise<void> {
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      this.notice = (await action()) ?? null;
    } catch (err) {
      this.error = messageOf(err, failed);
    } finally {
      this.busy = false;
    }
  }
}
