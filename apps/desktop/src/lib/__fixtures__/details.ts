import { vi } from "vitest";
import type { RowActions, Work } from "../rowActions";
import type { DownloadRow } from "../types";

/** Every action of a download, as a mock. */
export const mockActions = () =>
  ({
    inspect: vi.fn(),
    togglePause: vi.fn(),
    pause: vi.fn(),
    resume: vi.fn(),
    again: vi.fn(),
    open: vi.fn(),
    reveal: vi.fn(),
    refresh: vi.fn(),
    relink: vi.fn(),
    handOff: vi.fn(),
    extract: vi.fn(),
    stopWork: vi.fn(),
    convert: vi.fn(),
    moveToQueue: vi.fn(),
    arrange: vi.fn(),
    limit: vi.fn(),
    share: vi.fn(),
    stopSharing: vi.fn(),
    signIn: vi.fn(),
    copyUrls: vi.fn(),
    cancel: vi.fn(),
    remove: vi.fn(),
  }) satisfies RowActions;

export const noWork = (over: Partial<Work> = {}): Work => ({
  doing: new Map(),
  willExtract: () => false,
  queues: [],
  ...over,
});

/** What `DetailsPanel` needs to show this download. */
export const detailsProps = (row: DownloadRow) => ({
  open: true,
  dock: "bottom" as const,
  heightPx: 260,
  row,
  detail: null,
  liveSegments: null,
  logs: [],
  actions: mockActions(),
  work: noWork(),
  onClose: vi.fn(),
  onHeightChange: vi.fn(),
  onDockToggle: vi.fn(),
  onRestartFromZero: vi.fn(),
  onVerify: vi.fn(async () => null),
  onCopy: vi.fn(),
  onPreviewMedia: vi.fn(),
});
