/** The units of the capture threshold. They are the ones that `formatBytes` uses. */
export const SIZE_UNITS = { KB: 1024, MB: 1024 * 1024 } as const;
export type SizeUnit = keyof typeof SIZE_UNITS;

/** Bytes as a number that a person reads, in MB from 1 MB on, with two decimals at most. */
export function splitSize(bytes: number): { value: number; unit: SizeUnit } {
  const unit: SizeUnit = bytes >= SIZE_UNITS.MB || bytes === 0 ? "MB" : "KB";
  return { value: Math.round((bytes / SIZE_UNITS[unit]) * 100) / 100, unit };
}

/** The whole number of bytes to store, or `null` when the number is not usable. */
export function joinSize(value: number | null | undefined, unit: SizeUnit): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) return null;
  return Math.round(value * SIZE_UNITS[unit]);
}
