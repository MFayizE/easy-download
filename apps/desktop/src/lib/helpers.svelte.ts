import { listNames } from "./browsers";
import { messageOf } from "./errors";
import { api } from "./ipc";
import type { Preferences } from "./preferences.svelte";
import type { SidecarStatusDto } from "./types";

export const HELPERS_NOTE =
  "These programs are made by others and are not part of Downdeck. Downdeck downloads what you tick from GitHub, and checks it before each use. All other downloads work without them.";

/** What the user is asked about. The Windows installer asks the same (`windows/installer-hooks.nsh`). */
export const HELPER_GROUPS = [
  {
    names: ["yt-dlp", "deno"],
    title: "Save videos from sites such as YouTube",
    text: "yt-dlp finds the video. Deno runs the script of the page that yt-dlp needs for it.",
    licence:
      "yt-dlp project, Unlicense with parts under GPLv3+, 25–40 MB. Deno Land Inc., MIT, 40–45 MB (about 100 MB on disk).",
    megabytes: 70,
  },
  {
    names: ["ffmpeg"],
    title: "Best video quality, MP3 and cutting",
    text: "FFmpeg joins picture and sound, which sites send apart for high resolutions. It also turns a finished download into MP3 or MP4, or cuts it.",
    licence: "FFmpeg project, built by BtbN, LGPLv2.1+, about 83 MB.",
    megabytes: 83,
  },
] as const;

const LABELS: Record<string, string> = { deno: "Deno", node: "Node", ffmpeg: "FFmpeg" };
export const helperLabel = (name: string): string => LABELS[name] ?? name;
const POLL_MS = 1000;

export const usable = (row: SidecarStatusDto | undefined): boolean =>
  row?.installed === true && !row.below_minimum;

/** The free programs of others that Downdeck can use, for the whole main window. */
export class Helpers {
  rows = $state.raw<SidecarStatusDto[]>([]);
  /** Something is being set up. */
  busy = $state(false);
  /** Why the last try did not work. */
  error = $state<string | null>(null);
  #prefs: Preferences;
  #work: Promise<string> | null = null;

  constructor(prefs: Preferences) {
    this.#prefs = prefs;
  }

  /** The three things that a helper is needed for. Deno is only one of two possible runtimes. */
  readonly parts = $derived.by(() => {
    const node = usable(this.row("node"));
    return this.rows.length === 0
      ? []
      : ["yt-dlp", node ? "node" : "deno", "ffmpeg"].map((name) => ({
          name,
          label: helperLabel(name),
          ready: usable(this.row(name)),
        }));
  });
  /** What Downdeck can load by itself and what is not there yet. */
  readonly missing = $derived(
    this.parts
      .filter(({ name, ready }) => !ready && this.row(name)?.managed_install)
      .map(({ name }) => name),
  );
  /** The one that is loading now. */
  readonly loading = $derived.by(() => {
    const row = this.rows.find((r) => r.installing);
    if (!row?.installing) return null;
    const { done_bytes, total_bytes } = row.installing;
    const percent = total_bytes ? Math.floor((done_bytes / total_bytes) * 100) : null;
    return { label: helperLabel(row.name), percent };
  });

  row(name: string): SidecarStatusDto | undefined {
    return this.rows.find((r) => r.name === name);
  }

  async load(): Promise<void> {
    this.rows = await api.listSidecars();
  }

  /** The answer of the user. Nothing is loaded without a name in it. */
  setUp(names: string[]): Promise<string> {
    this.#prefs.update({ helpersWanted: names });
    return this.finish();
  }

  /** Installs what the user agreed to and what is not there yet, also from an earlier start. */
  finish(): Promise<string> {
    if (!this.#work) {
      this.busy = true;
      this.error = null;
      this.#work = this.#installAll().finally(() => {
        this.#work = null;
        this.busy = false;
      });
    }
    return this.#work;
  }

  async #installAll(): Promise<string> {
    const done: string[] = [];
    const failed: string[] = [];
    let reason = "";
    const poll = setInterval(() => void this.load().catch(() => {}), POLL_MS);
    try {
      for (;;) {
        const name = this.#prefs.helpersWanted.find((n) => !failed.includes(n));
        if (!name) break;
        try {
          await this.#install(name);
          done.push(name);
          const left = this.#prefs.helpersWanted.filter((n) => n !== name);
          this.#prefs.update({ helpersWanted: left });
        } catch (err) {
          failed.push(name);
          reason ||= messageOf(err, "");
        }
      }
    } finally {
      clearInterval(poll);
      await this.load().catch(() => {});
    }
    const list = (names: string[]) => listNames(names.map(helperLabel));
    if (failed.length > 0) {
      this.error = `Could not set up ${list(failed)}. ${reason} Downdeck tries again when it starts.`;
      throw { message: this.error };
    }
    return done.length > 0 ? `Installed and verified ${list(done)}.` : "";
  }

  async #install(name: string): Promise<void> {
    await this.load();
    // The window can be closed and opened again meanwhile. The daemon goes on with its work.
    while (this.row(name)?.installing) {
      await new Promise((resolve) => setTimeout(resolve, POLL_MS));
      await this.load();
    }
    if (usable(this.row(name))) return;
    await api.installSidecar({
      name,
      variant: name === "ffmpeg" ? "lgpl" : "upstream",
      licenseAccepted: true,
    });
  }
}

/** What the user ticks. Everything that is missing is ticked at first, and nothing is loaded by it. */
export class HelperPick {
  #source: () => Helpers;
  #left = $state.raw<string[]>([]);

  constructor(source: () => Helpers) {
    this.#source = source;
  }

  get helpers(): Helpers {
    return this.#source();
  }

  readonly groups = $derived.by(() =>
    HELPER_GROUPS.map((group) => {
      const names: readonly string[] = group.names;
      const missing = names.filter((name) => this.helpers.missing.includes(name));
      // Node takes the place of Deno.
      const ready = this.helpers.parts.every(
        (part) => part.ready || !names.includes(part.name === "node" ? "deno" : part.name),
      );
      const state = missing.length > 0 ? "missing" : ready ? "ready" : "by_hand";
      return { ...group, missing, state, ticked: !this.#left.includes(group.title) };
    }),
  );
  readonly #chosen = $derived(this.groups.filter((g) => g.state === "missing" && g.ticked));
  /** The programs to load. */
  readonly names = $derived(this.#chosen.flatMap((group) => group.missing));
  /** The words of the button that loads them. */
  readonly action = $derived.by(() => {
    const megabytes = this.#chosen.reduce((sum, group) => sum + group.megabytes, 0);
    return megabytes > 0 ? `Accept and download, about ${megabytes} MB` : "Accept and download";
  });

  toggle(title: string): void {
    this.#left = this.#left.includes(title)
      ? this.#left.filter((t) => t !== title)
      : [...this.#left, title];
  }
}
