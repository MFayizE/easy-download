export type ConnectionState =
  | "unknown"
  | "connected"
  | "daemon_offline"
  | "host_missing"
  | "update_required";

export interface TrustedHostRule {
  host: string;
  includeSubdomains: boolean;
}

export interface BypassHostRule {
  host: string;
  includeSubdomains: boolean;
}

export interface ExtensionSettings {
  captureEnabled: boolean;
  minSizeBytes: number;
  includeExtensions: string[];
  excludeExtensions: string[];
  includeMimes: string[];
  bypassHosts: BypassHostRule[];
  trustedHosts: TrustedHostRule[];
  alarmPeriodSecs: number;
  /** A download button on videos. It needs the access to all sites as well. */
  videoButton: boolean;
  /** Hostnames where the user hid the floating video button. */
  videoButtonMutedHosts?: string[];
}

export interface MethodCacheEntry {
  url: string;
  method: string;
  tabId: number;
  requestId: string;
  ts: number;
  tainted: boolean;
}

export interface MethodCacheState {
  entries: Record<string, MethodCacheEntry>;
  requestTaint: Record<string, boolean>;
  requestTab: Record<string, number>;
  order: string[];
}

export interface DownloadLike {
  id: number;
  url: string;
  finalUrl?: string;
  referrer?: string;
  filename?: string;
  incognito?: boolean;
  mime?: string;
  totalBytes?: number;
  fileSize?: number;
  byExtensionId?: string;
  canResume?: boolean;
  state?: string;
  cookieStoreId?: string;
  tabId?: number;
}

export type ClassifyReason =
  | "ok"
  | "not_in_progress"
  | "incognito"
  | "extension_initiated"
  | "unsupported_scheme"
  | "below_size_threshold"
  | "not_in_include_list"
  | "capture_disabled"
  | "bypass_host"
  | "excluded_extension"
  | "one_shot_bypass"
  | "not_get"
  | "no_get_evidence"
  | "handoff_limit_reached";

export type ClassifyResult =
  | {
      intercept: true;
      reason: "ok";
      effectiveUrl: string;
      host: string;
      ext: string;
      /** Nothing shows how the browser asked for the file, so Downdeck must get the same one. */
      needsMatch: boolean;
    }
  | { intercept: false; reason: ClassifyReason };

export interface HandoffLogEntry {
  ts: number;
  outcome: "committed" | "fail_open";
  reason: string;
  duplicatePossible?: boolean;
  authPromptHost?: string;
}

export interface RecentHandoff {
  id: string;
  filename: string;
  state: string;
  ts: number;
}

export interface AttentionSummary {
  id: string;
  filename: string;
  host: string;
  referrer?: string;
  age_secs: number;
}

export interface StatusSummary {
  activeDownloads: number;
  queued: number;
  globalBps: number;
  awaitingRefresh: number;
  maxConcurrent?: number;
}

export interface DaemonInfo {
  state: "online" | "offline";
  version?: string;
  portable?: boolean;
}

export interface HostStatusSnapshot {
  connection: ConnectionState;
  daemonVersion?: string;
  hostVersion?: string;
  status: StatusSummary;
  attention: AttentionSummary[];
  recent: RecentHandoff[];
  log: HandoffLogEntry[];
  pendingTrustHost?: string;
  bypassNextUntil: number;
  permissionsGranted: {
    allUrls: boolean;
    cookies: boolean;
  };
  settings: ExtensionSettings;
}
