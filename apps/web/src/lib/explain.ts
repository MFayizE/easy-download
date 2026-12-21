import { ApiError } from "./api";

/** Actionable text for every way a login can fail (never echoes the key). */
export function explainLoginError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.status === 429) {
      const wait = err.retryAfterSecs ? ` Try again in about ${err.retryAfterSecs} seconds.` : "";
      return `Too many failed attempts from this address.${wait}`;
    }
    if (err.status === 403 && /cookie_login_disabled/.test(err.message)) {
      return "Browser sign-in is disabled on this server: it is listening without TLS. Use the HTTPS address, or use the CLI with your API key.";
    }
    if (err.status === 403) {
      return "The server refused the sign-in (the page origin does not match the server's public origin).";
    }
    if (err.status === 401) return "That API key was not accepted.";
    if (err.status === 503) return "The server is busy verifying keys. Try again in a moment.";
    if (err.status === 0) return "Cannot reach the daemon.";
  }
  return "Sign-in failed.";
}
