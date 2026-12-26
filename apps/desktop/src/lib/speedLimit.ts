export const BYTES_PER_MB = 1_000_000;

/** Bytes per second from a field in MB/s. Empty and 0 mean that there is no limit. */
export const bpsOf = (mb: number | null | undefined): number | null =>
  mb && mb > 0 ? Math.round(mb * BYTES_PER_MB) : null;
