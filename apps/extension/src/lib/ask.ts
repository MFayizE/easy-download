import { browser } from "wxt/browser";

/** The answer of the background page when it could not do what it was asked. */
export const NOT_DONE = { error: "not_done" } as const;

/** Asks the background page. Throws if it could not do it, so that nothing reports a success. */
export async function ask<T>(message: { type: string } & Record<string, unknown>): Promise<T> {
  const answer: unknown = await browser.runtime.sendMessage(message);
  if ((answer as { error?: unknown } | null | undefined)?.error === NOT_DONE.error) {
    throw new Error(NOT_DONE.error);
  }
  return answer as T;
}
