import { api } from "./ipc";
import type { DownloadDetailView, InspectedSegmentsPayload } from "./types";

const POSTPROC_POLL_MS = 2000;

/** The download that the inspector shows. */
export class Inspector {
  id = $state<string | null>(null);
  detail = $state<DownloadDetailView | null>(null);
  segments = $state<InspectedSegmentsPayload | null>(null);
  #timer: ReturnType<typeof setTimeout> | undefined;

  show(id: string | null): void {
    this.id = id;
    this.detail = null;
    this.segments = null;
    // Rust sends the segments of this download only.
    void api.setInspectedDownload(id).catch(() => {});
    if (id) void this.reload(id);
  }

  /** Reads the details again if this download is the one on display. */
  async reload(id: string): Promise<void> {
    if (this.id !== id) return;
    try {
      const detail = await api.getDownloadDetail(id);
      if (this.id !== id) return;
      this.detail = detail;
      // No event tells when the checks and actions after a download are over.
      if (detail.postprocStatus === "running") {
        clearTimeout(this.#timer);
        this.#timer = setTimeout(() => void this.reload(id), POSTPROC_POLL_MS);
      }
    } catch {
      // The row still shows the summary.
    }
  }

  receiveSegments(payload: InspectedSegmentsPayload): void {
    if (payload.id === this.id) this.segments = payload;
  }

  destroy(): void {
    clearTimeout(this.#timer);
  }
}
