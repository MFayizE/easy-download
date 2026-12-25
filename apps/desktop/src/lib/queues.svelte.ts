/**
 * Named Download Queues store (Phase 9, Milestone 9.3).
 * Persists custom queue definitions in `localStorage` and evaluates schedule windows locally.
 */
export interface DownloadQueueSpec {
  id: string;
  name: string;
  maxConcurrent: number;
  maxBps: number | null;
  scheduleStartHour: number | null;
  scheduleEndHour: number | null;
  enabled: boolean;
}

const STORAGE_KEY = "downdeck_named_queues_v1";

export const DEFAULT_QUEUES: readonly DownloadQueueSpec[] = [
  {
    id: "default",
    name: "Main Queue",
    maxConcurrent: 4,
    maxBps: null,
    scheduleStartHour: null,
    scheduleEndHour: null,
    enabled: true,
  },
  {
    id: "overnight",
    name: "Overnight Bulk",
    maxConcurrent: 2,
    maxBps: null,
    scheduleStartHour: 23,
    scheduleEndHour: 6,
    enabled: true,
  },
];

export function isQueueActiveNow(queue: DownloadQueueSpec, hour = new Date().getHours()): boolean {
  if (!queue.enabled) return false;
  const { scheduleStartHour: s, scheduleEndHour: e } = queue;
  if (s === null || e === null) return true;
  return s <= e ? hour >= s && hour < e : hour >= s || hour < e;
}

export function formatQueueSchedule(queue: DownloadQueueSpec): string {
  const { scheduleStartHour: s, scheduleEndHour: e } = queue;
  if (s === null || e === null) return "Always active";
  const pad = (h: number) => `${String(h).padStart(2, "0")}:00`;
  return `${pad(s)}–${pad(e)}`;
}

export function loadNamedQueues(): DownloadQueueSpec[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_QUEUES.map((q) => ({ ...q }));
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed) || parsed.length === 0) {
      return DEFAULT_QUEUES.map((q) => ({ ...q }));
    }
    return parsed as DownloadQueueSpec[];
  } catch {
    return DEFAULT_QUEUES.map((q) => ({ ...q }));
  }
}

export function saveNamedQueues(queues: readonly DownloadQueueSpec[]): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(queues));
  } catch {
    // Storage unavailable in restricted contexts.
  }
}
