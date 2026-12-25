import type { NativeHostStatusRowView } from "./types";

const NAMES: Record<string, string> = {
  chrome: "Chrome",
  edge: "Edge",
  brave: "Brave",
  chromium: "Chromium",
  firefox: "Firefox",
};

export const browserName = (id: string): string => NAMES[id] ?? id;

/** The page of the browser where extensions are added by hand. */
export const extensionsPage = (id: string): string =>
  `${id === "edge" || id === "brave" ? id : "chrome"}://extensions`;

export const developerModeAt = (id: string): string =>
  id === "edge" ? "on the left side of the page" : "at the top right of the page";

/** "Chrome", "Chrome and Edge", "Chrome, Edge and Firefox" */
export function listNames(names: string[], word: "and" | "or" = "and"): string {
  const last = names.at(-1) ?? "";
  return names.length < 2 ? last : `${names.slice(0, -1).join(", ")} ${word} ${last}`;
}

export type BrowserStep = "connect" | "add_extension" | "none";

export interface BrowserStatus {
  label: string;
  tone: "ok" | "warn" | "err" | "";
  /** What it means, or what to do about it. */
  hint: string;
  step: BrowserStep;
}

function ago(ms: number, now: number): string {
  const minutes = Math.max(0, Math.floor((now - ms) / 60_000));
  if (minutes < 60) return minutes < 2 ? "just now" : `${minutes} minutes ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return hours === 1 ? "1 hour ago" : `${hours} hours ago`;
  return `${Math.floor(hours / 24)} days ago`;
}

/** What a person has to know about one browser. "Connected" needs a real contact of the extension. */
export function browserStatus(row: NativeHostStatusRowView, now = Date.now()): BrowserStatus {
  const name = browserName(row.browser);
  if (row.state === "foreign") {
    return { label: "Used by another program", tone: "err", hint: row.detail, step: "none" };
  }
  if (row.state === "unsupported_sandbox") {
    return {
      label: "Not possible",
      tone: "err",
      hint: `This ${name} runs in a sandbox (Snap or Flatpak). Install its .deb or .rpm version.`,
      step: "none",
    };
  }
  if (row.state === "installed" && row.lastContactMs !== null) {
    return {
      label: "Connected",
      tone: "ok",
      hint: `The extension was last here ${ago(row.lastContactMs, now)}.`,
      step: "none",
    };
  }
  if (row.extension === "none") {
    return {
      label: "Not available yet",
      tone: "",
      hint: `The Downdeck extension for ${name} is not published yet. You can still drag links into Downdeck.`,
      step: "none",
    };
  }
  if (row.state === "stale") {
    return {
      label: "Needs repair",
      tone: "warn",
      hint: "A file of the connection is missing.",
      step: "connect",
    };
  }
  if (row.state !== "installed") {
    return { label: "Not connected", tone: "", hint: "", step: "connect" };
  }
  return {
    label: "Waiting for the extension",
    tone: "warn",
    hint: "If you have added it already, click its icon once.",
    step: "add_extension",
  };
}

/**
 * Browsers to show at once. The others are not on this computer, or in an unusual place, also when
 * an entry for them exists.
 */
export function isShown(row: NativeHostStatusRowView, all: NativeHostStatusRowView[]): boolean {
  if (row.onThisComputer || row.lastContactMs !== null) return true;
  if (row.state === "installed") return false;
  // An entry that another browser shares is there because of that browser.
  const shared = all.some((r) => r.onThisComputer && row.sharedWith.includes(r.browser));
  return row.state !== "absent" && !shared;
}

/** The browsers of this computer, by whether the extension in them has reached Downdeck. */
export function connections(rows: NativeHostStatusRowView[]): { on: string[]; off: string[] } {
  const shown = rows.filter((row) => isShown(row, rows));
  const names = (on: boolean) =>
    shown.filter((row) => (browserStatus(row).tone === "ok") === on).map((r) => browserName(r.browser));
  return { on: names(true), off: names(false) };
}

/** What is left to do before downloads can come from a browser. `done` as soon as one works. */
function setupState(rows: NativeHostStatusRowView[]): {
  step: BrowserStep | "done";
  /** Names of the browsers that the step is about. */
  browsers: string[];
} {
  const found = rows.filter((row) => isShown(row, rows));
  const shown = (found.length > 0 ? found : rows)
    .map((row) => ({ name: browserName(row.browser), status: browserStatus(row) }));
  const names = (find: (status: BrowserStatus) => boolean) =>
    shown.filter(({ status }) => find(status)).map(({ name }) => name);
  const connected = names((status) => status.tone === "ok");
  if (connected.length > 0) return { step: "done", browsers: connected };
  for (const step of ["add_extension", "connect"] as const) {
    const browsers = names((status) => status.step === step);
    if (browsers.length > 0) return { step, browsers };
  }
  return { step: "none", browsers: [] };
}

export interface SetupHint {
  done: boolean;
  title: string;
  text: string;
  /** The label of the button that leads to the settings. Without one, nothing can be done now. */
  action?: string;
}

/** The words for the first steps, in the empty deck and above the list. */
export function setupHint(rows: NativeHostStatusRowView[]): SetupHint {
  const { step, browsers } = setupState(rows);
  switch (step) {
    case "done":
      return {
        done: true,
        title: "Your browser is connected",
        text: `Downloads from ${listNames(browsers)} go to Downdeck.`,
      };
    case "add_extension":
      return {
        done: false,
        title: "One step left for your browser",
        text: `Add the Downdeck extension in ${listNames(browsers, "or")}. If it is there already, click its icon once.`,
        action: "Add extension",
      };
    case "connect":
      return {
        done: false,
        title: "Connect your browser",
        text: `Let ${listNames(browsers, "or")} send downloads to Downdeck.`,
        action: "Connect browser",
      };
    case "none":
      return {
        done: false,
        title: "Browser extension",
        text: "The extension for your browser is not published yet. You can paste links or drop them here.",
      };
  }
}
