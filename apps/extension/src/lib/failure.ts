/** Why a download stayed in the browser, in words. Codes are for programs, not for people. */
const WHY: Record<string, string> = {
  host_missing: "This browser is not connected to Downdeck.",
  daemon_offline: "Downdeck is not running.",
  unsupported_version: "Downdeck and this extension do not fit together. Update both.",
  timeout: "Downdeck did not answer in time.",
  confirm_timeout: "The download did not start in time.",
  queued: "Downdeck has no free place at the moment.",
  queue_full: "Downdeck has no free place at the moment.",
  rate_limited: "Downdeck got too many requests at once.",
  too_many_items: "There were too many links at once.",
  invalid_url: "The address is not valid.",
  unsupported_scheme: "Only http and https addresses work.",
  header_rejected: "Downdeck did not accept the login data of this site.",
  awaitingrefresh: "The site wants a login, or the link has expired.",
  failed: "Downdeck could not load the file.",
  different_file: "The site sent Downdeck another file than the browser.",
  unverified: "Downdeck could not check that it gets the same file as the browser.",
  cancelled: "The download was cancelled in Downdeck.",
};

/** A sentence for a code of this extension, the native host or the daemon. Sentences stay. */
export function whyKept(reason: string | undefined): string {
  const known = WHY[(reason ?? "").toLowerCase()];
  if (known) return known;
  return reason && /\s/.test(reason) ? reason : "Something did not work in Downdeck.";
}
