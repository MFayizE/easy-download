import type { HeaderDto } from "./types";

/** One line of the header editor. `key` only identifies the line on screen. */
export interface HeaderDraft extends HeaderDto {
  key: number;
}

const SENSITIVE = /auth|cookie|token|key|secret|session|password|credential/i;

/** Whether the value is hidden until the user asks for it. A header without a name is hidden too. */
export function isSensitiveHeader(name: string): boolean {
  const trimmed = name.trim();
  return trimmed === "" || SENSITIVE.test(trimmed);
}

/** What is sent: empty lines are dropped, and spaces around names and values do not count. */
export function headersToSend(drafts: readonly HeaderDraft[]): HeaderDto[] {
  // Only spaces: a line break must reach the check in Rust and be refused there.
  const trim = (text: string) => text.replace(/^ +| +$/g, "");
  return drafts
    .map(({ name, value }) => ({ name: trim(name), value: trim(value) }))
    .filter(({ name, value }) => name !== "" || value !== "");
}
