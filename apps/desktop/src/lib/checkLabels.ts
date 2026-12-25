import type { SignatureView } from "./types";

/** What a minisign check says, in one line. */
export function formatSignature(signature: SignatureView): string {
  const key = signature.keyId ?? "unknown";
  switch (signature.status) {
    case "verified":
      return `Verified with the approved key ${signature.keyName ?? ""} (${key})`;
    case "not_verified":
      return `Present, not verified: key ${key} is not approved`;
    case "unsupported":
      return "Present, not verified: this signature format is not supported";
    case "failed":
      return "Failed: the file or its signature was changed. The file is not opened, extracted or used.";
    case "none":
      return "No signature found";
  }
}

const POSTPROC_LABELS: Record<string, string> = {
  running: "Checks and actions are running…",
  ok: "Checks and actions finished",
  completed_with_warnings: "Finished with warnings",
  blocked: "Stopped by a check",
  interrupted: "Interrupted before it finished",
};

export function formatPostproc(status: string, message?: string | null): string {
  const label = POSTPROC_LABELS[status] ?? status;
  return message ? `${label}: ${message}` : label;
}
