/** Wire types of the daemon's `/v1` API (snake_case, exactly as `dm-protocol` serializes them). */

export type Scope = "read" | "control" | "admin";

export type DownloadState =
  | "Queued"
  | "Probing"
  | "Running"
  | "Paused"
  | "AwaitingRefresh"
  | "Verifying"
  | "Finalizing"
  | "Completed"
  | "Failed"
  | "Cancelled";

export interface DownloadSummary {
  id: string;
  state: DownloadState;
  original_url: string;
  filename: string;
  dest_dir: string;
  final_path?: string;
  total_bytes?: number;
  downloaded_bytes: number;
  category: string;
  error_code?: string;
  /** Why it failed or waits, in a sentence for the user. */
  error_message?: string;
  created_at: number;
  updated_at: number;
  completed_at?: number;
  pause_reason?: "metered";
}

/** A row as shown in the table: the summary plus live telemetry patched from `ProgressBatch`. */
export interface Row extends DownloadSummary {
  speed_bps: number;
  eta_secs: number | null;
  protocol: string | null;
}

export interface ListDownloadsResponse {
  items: DownloadSummary[];
  next_cursor?: string;
}

export interface SearchResponse {
  items: DownloadSummary[];
  total_estimate: number;
  elapsed_ms: number;
}

export interface StatsResponse {
  counts_by_state: Record<string, number>;
  counts_by_category: Record<string, number>;
  global_bps: number;
  active: number;
  queued: number;
}

export interface Health {
  api_version: number;
  daemon_version: string;
  active_downloads: number;
  uptime_ms: number;
  insecure?: boolean;
}

export interface AuthSession {
  scope: Scope;
  csrf: string;
  expires_in: number;
}

export interface EnqueueResponse {
  id: string;
  state: DownloadState;
}

export interface SettingsView {
  default_dest_dir: string;
  max_concurrent_downloads: number;
  default_max_conns_per_download: number;
  write_buffer_mb: number;
  global_max_bps?: number;
  overwrite_existing: boolean;
}

export interface PeerInfo {
  addr: string;
  bytes_downloaded: number;
  evicted: boolean;
}

export interface WebSeedStatus {
  host: string;
  bytes_downloaded: number;
  evicted: boolean;
}

export interface DownloadPeers {
  id: string;
  is_torrent: boolean;
  peer_count: number;
  peers: PeerInfo[];
  peers_redacted: boolean;
  bytes_from_peers: number;
  bytes_from_webseeds: number;
  webseeds: WebSeedStatus[];
}

export type SlowCause =
  | "user_speed_limit"
  | "schedule_speed_limit"
  | "rtt_bufferbloat"
  | "server_per_conn_cap"
  | "server_throttling"
  | "disk_backpressure"
  | "metered_paused"
  | "retries"
  | "low_peer_count"
  | "not_slow"
  | "unknown";

export type SlowAction =
  | "change_speed_limit"
  | "change_schedule"
  | "wait_for_server"
  | "use_faster_disk"
  | "resume_anyway";

/** `GET /v1/downloads/{id}/diagnostics`. Only measured numbers are present. */
export interface DownloadDiagnostics {
  id: string;
  state: DownloadState;
  cause: SlowCause;
  action?: SlowAction;
  evidence: {
    speed_bps?: number;
    limit_bps?: number;
    network_wait_pct?: number;
    limit_wait_pct?: number;
    disk_wait_pct?: number;
    connections?: number;
    max_connections?: number;
    bps_per_connection?: number;
    latency_ms?: number;
    best_latency_ms?: number;
    http_status?: number;
    retry_in_secs?: number;
    retries?: number;
    peers?: number;
  };
}

export interface ProgressItem {
  id: string;
  downloaded_bytes: number;
  total_bytes?: number;
  speed_bps: number;
  eta_secs?: number;
  protocol?: string;
}

export type DownloadEvent =
  | { type: "ProgressBatch"; seq: number; ts_ms: number; global_bps: number; items: ProgressItem[] }
  | { type: "StateChanged"; id: string; from: DownloadState; to: DownloadState; ts_ms: number }
  | { type: "Completed"; id: string; final_path: string; total_bytes: number; blake3_hex: string }
  | { type: "DownloadFailed"; id: string; code: string; message: string; retryable: boolean }
  | { type: "Lagged"; missed: number }
  | { type: string; [k: string]: unknown };
