import { connections, setupHint } from "./browsers";
import { api } from "./ipc";
import type { NativeHostStatusRowView } from "./types";

/** The browsers of this computer and whether their extension reaches Downdeck, for the whole window. */
export class BrowserLinks {
  rows = $state.raw<NativeHostStatusRowView[]>([]);
  /** Names of the browsers that work, and of those that do not. */
  readonly names = $derived(connections(this.rows));
  /** What is left to do. `null` until it is known. */
  readonly setup = $derived(this.rows.length > 0 ? setupHint(this.rows) : null);

  async load(): Promise<void> {
    this.rows = await api.nativeHostStatus();
  }
}
