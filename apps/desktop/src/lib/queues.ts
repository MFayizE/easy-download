import { formatHour, formatSpeed } from "./format";
import type { DownloadRow, QueueDto } from "./types";

/** The place of a waiting download, and its own speed limit. */
export function lineNote({ state, linePlace, maxBps }: DownloadRow): string[] {
  const notes: string[] = [];
  if (state === "Queued" && linePlace) {
    notes.push(linePlace === 1 ? "Next in line" : `Number ${linePlace} in line`);
  }
  if (maxBps && state !== "Completed") notes.push(`At most ${formatSpeed(maxBps)}`);
  return notes;
}

/** The queue that is always there. It follows the general settings only. */
export const MAIN_QUEUE = "default";
/** As many as the daemon takes, beside the main one. */
export const MAX_QUEUES = 15;

/** What a queue does, in one line. */
export function queueRules(queue: QueueDto): string {
  const rules = [`${queue.maxConcurrent} at a time`];
  if (queue.maxBps) rules.push(formatSpeed(queue.maxBps));
  if (queue.startHour !== null && queue.endHour !== null) {
    rules.push(`${formatHour(queue.startHour)} to ${formatHour(queue.endHour)}`);
  }
  if (!queue.enabled) rules.push("on hold");
  return rules.join(", ");
}

/** As in the daemon (`QueueRegistry::is_active_at_hour`). */
function isOpen({ enabled, startHour, endHour }: QueueDto, hour: number): boolean {
  if (!enabled) return false;
  if (startHour === null || endHour === null) return true;
  return startHour < endHour
    ? hour >= startHour && hour < endHour
    : hour >= startHour || hour < endHour;
}

/** The named queue of a download, and what the download waits for there. */
export function queueNote(
  row: Pick<DownloadRow, "state" | "queue">,
  queues: readonly QueueDto[],
  hour = new Date().getHours(),
): string {
  const queue = row.queue && queues.find(({ id }) => id === row.queue);
  if (!queue || row.state === "Completed" || row.state === "Cancelled") return "";
  if (row.state !== "Queued" || isOpen(queue, hour)) return `Queue ${queue.name}`;
  if (!queue.enabled) return `The queue ${queue.name} is on hold`;
  return `Queue ${queue.name}, starts at ${formatHour(queue.startHour ?? 0)}`;
}

/** An id for a new queue. The user only sees the name. */
export function newQueueId(name: string, queues: readonly QueueDto[]): string {
  const slug = name.toLowerCase().replace(/[^a-z\d]+/g, "-").replace(/^-|-$/g, "").slice(0, 28);
  const base = slug || "queue";
  const taken = [MAIN_QUEUE, ...queues.map((queue) => queue.id)];
  let id = base;
  for (let n = 2; taken.includes(id); n += 1) id = `${base}-${n}`;
  return id;
}
