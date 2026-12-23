/** The message of a failed command. Rust has already removed paths and secrets from it. */
export function messageOf(err: unknown, fallback: string): string {
  const message = (err as { message?: unknown } | null | undefined)?.message;
  return typeof message === "string" && message !== "" ? message : fallback;
}
