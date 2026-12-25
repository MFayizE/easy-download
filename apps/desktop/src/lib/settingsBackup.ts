import { loadNamedQueues, saveNamedQueues, type DownloadQueueSpec } from "./queues.svelte";
import type { RoutingRuleDto, ScheduleConfigDto } from "./types";

/** Versioned, secret-free backup payload for portable settings, rules, schedule, and named queues. */
export interface DowndeckBackupV1 {
  schema: "downdeck-backup-v1";
  exportedAt: string;
  queues: DownloadQueueSpec[];
  rules?: RoutingRuleDto[];
  schedule?: ScheduleConfigDto | null;
  ui: {
    completionSound?: boolean;
    quietHours?: boolean;
    autoSortByCategory?: boolean;
  };
}

const UX_PREFS_KEY = "downdeck_ux_prefs_v1";

export function loadUxPrefs(): {
  completionSound: boolean;
  quietHours: boolean;
  autoSortByCategory: boolean;
} {
  try {
    const raw = localStorage.getItem(UX_PREFS_KEY);
    if (!raw) return { completionSound: false, quietHours: true, autoSortByCategory: true };
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    return {
      completionSound: parsed.completionSound === true,
      quietHours: parsed.quietHours !== false,
      autoSortByCategory: parsed.autoSortByCategory !== false,
    };
  } catch {
    return { completionSound: false, quietHours: true, autoSortByCategory: true };
  }
}

export function saveUxPrefs(next: {
  completionSound: boolean;
  quietHours: boolean;
  autoSortByCategory: boolean;
}): void {
  try {
    localStorage.setItem(UX_PREFS_KEY, JSON.stringify(next));
  } catch {
    // Restricted storage context.
  }
}

export function buildSettingsBackupJson(extra?: {
  rules?: RoutingRuleDto[];
  schedule?: ScheduleConfigDto | null;
}): string {
  const payload: DowndeckBackupV1 = {
    schema: "downdeck-backup-v1",
    exportedAt: new Date().toISOString(),
    queues: loadNamedQueues(),
    ...(extra?.rules ? { rules: extra.rules } : {}),
    ...(extra?.schedule !== undefined ? { schedule: extra.schedule } : {}),
    ui: loadUxPrefs(),
  };
  return JSON.stringify(payload, null, 2);
}

export function importSettingsBackupJson(
  raw: string,
):
  | { ok: true; queueCount: number; rules: RoutingRuleDto[]; schedule: ScheduleConfigDto | null }
  | { ok: false; error: string } {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { ok: false, error: "This file is not valid JSON." };
  }
  if (!parsed || typeof parsed !== "object") {
    return { ok: false, error: "Invalid backup format." };
  }
  const obj = parsed as Record<string, unknown>;
  if (obj.schema !== "downdeck-backup-v1" || !Array.isArray(obj.queues)) {
    return { ok: false, error: "Unrecognized Downdeck backup version." };
  }
  const validQueues = obj.queues.filter(
    (q): q is DownloadQueueSpec =>
      Boolean(q && typeof q === "object" && typeof (q as DownloadQueueSpec).id === "string" && typeof (q as DownloadQueueSpec).name === "string"),
  );
  if (validQueues.length > 0) saveNamedQueues(validQueues.slice(0, 16));
  if (obj.ui && typeof obj.ui === "object") {
    const ui = obj.ui as Record<string, unknown>;
    saveUxPrefs({
      completionSound: ui.completionSound === true,
      quietHours: ui.quietHours !== false,
      autoSortByCategory: ui.autoSortByCategory !== false,
    });
  }
  const rules = Array.isArray(obj.rules) ? (obj.rules as RoutingRuleDto[]) : [];
  const schedule =
    obj.schedule && typeof obj.schedule === "object"
      ? (obj.schedule as ScheduleConfigDto)
      : null;
  return { ok: true, queueCount: validQueues.length, rules, schedule };
}
