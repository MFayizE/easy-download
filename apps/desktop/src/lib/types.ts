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

export type FilePresence = "NotFinalized" | "Present" | "Relocated" | "Missing";

export type ThemePref = "system" | "light" | "dark";
export type DensityPref = "default" | "compact";

export interface ColumnPref {
  id: ColumnId;
  width: number;
  visible: boolean;
}

export type ColumnId =
  | "select"
  | "filename"
  | "size"
  | "speed"
  | "eta"
  | "protocol"
  | "status"
  | "added"
  | "category"
  | "destDir";

export interface SortPref {
  field: string;
  dir: "asc" | "desc";
}

export type ChecksumAlgo = "blake3" | "sha256" | "sha512" | "md5";
export type Http3Mode = "disabled" | "auto" | "prefer";
export type SegmentState = "Pending" | "Active" | "Done";
export type RefreshVerificationMethod = "etag" | "block0_blake3" | "restart_from_zero";

/** Whether the system starts Downdeck when the user signs in. Not possible for the portable version. */
export interface StartupView {
  available: boolean;
  on: boolean;
}

export interface UiPreferencesView {
  theme: ThemePref;
  density: DensityPref;
  sidebarCollapsed: boolean;
  sidebarWidth: number;
  drawerOpen: boolean;
  drawerHeight: number;
  drawerDock: "bottom" | "right";
  dropBasketEnabled: boolean;
  recentCommands: string[];
  columns: ColumnPref[];
  sort: SortPref;
  silentMode: boolean;
  clipboardMonitor?: boolean;
  mediaPlayerPath?: string | null;
  meteredOfferSeen?: boolean;
  firstRunDismissed?: boolean;
  askWhereToSave?: boolean;
  /** A window shows the progress of new downloads. */
  showProgress?: boolean;
  /** The user has closed the start screen. */
  welcomeSeen?: boolean;
  /** Those that the user agreed to and that are not installed yet. */
  helpersWanted?: string[];
}

export interface UiPreferencesPatch {
  theme?: ThemePref;
  density?: DensityPref;
  sidebarCollapsed?: boolean;
  sidebarWidth?: number;
  drawerOpen?: boolean;
  drawerHeight?: number;
  drawerDock?: "bottom" | "right";
  dropBasketEnabled?: boolean;
  recentCommands?: string[];
  columns?: ColumnPref[];
  sort?: SortPref;
  silentMode?: boolean;
  clipboardMonitor?: boolean;
  mediaPlayerPath?: string | null;
  meteredOfferSeen?: boolean;
  firstRunDismissed?: boolean;
  askWhereToSave?: boolean;
  /** A window shows the progress of new downloads. */
  showProgress?: boolean;
  welcomeSeen?: boolean;
  helpersWanted?: string[];
}

/** A browser download whose folder the user is asked for. */
export interface SaveItemView {
  id: string;
  filename: string;
  site: string;
  folder: string;
  state: DownloadState;
  downloadedBytes: number;
  totalBytes: number | null;
}

export interface SavePromptView {
  items: SaveItemView[];
  recentFolders: string[];
  /** Archives are extracted if nothing else is chosen. */
  autoExtract: boolean;
  theme: ThemePref;
}

/** A download as the progress window shows it. */
export interface ProgressEntry {
  row: DownloadRow;
  /** It can go on after a break. Otherwise it starts again. */
  acceptRanges: boolean;
  /** What is done with the complete file, or what became of it. */
  postprocStatus: string | null;
  postprocMessage: string | null;
  segments: SegmentViewDto[];
}

export interface ProgressWindowView {
  /** The newest one is the first. */
  items: ProgressEntry[];
  /** Of all downloads, also of those that are not in the window. */
  stats: StatsView;
  closeWhenDone: boolean;
  /** The window opens by itself. */
  shows: boolean;
  theme: ThemePref;
}

/** What the frame of the progress window shows. */
export interface ArrangeProgressArgs {
  /** Of what the window holds, in CSS pixels. */
  height: number;
  title: string;
  /** Absent: not known. */
  percent?: number;
  standing: "running" | "paused" | "failed" | "done";
}

export interface SaveItemArgs {
  id: string;
  filename: string;
  /** Only when it differs from what the settings say. */
  extract?: boolean;
  password?: string;
}

export interface FinishSaveArgs {
  items: SaveItemArgs[];
  /** `null`: each file stays in the folder it already has. */
  folder: FolderChoice | null;
  stopAsking: boolean;
}

/** `unknown` counts as not metered. */
export type MeteredStatus = "metered" | "unmetered" | "unknown";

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
  | "resume_anyway"
  | "wait_for_server"
  | "use_faster_disk";

/** `GET /v1/downloads/{id}/diagnostics`; a number that was not measured is absent. */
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

export interface HeaderDto {
  name: string;
  value: string;
}

export interface AddUrlArgs {
  url: string;
  destDir?: string;
  startPaused?: boolean;
  filename?: string;
  headers?: HeaderDto[];
  expectedChecksum?: { algo: ChecksumAlgo; hex: string };
  /** The only hosts that the download may contact. Absent: every host. */
  allowedHosts?: string[];
  allowPrivateNetwork?: boolean;
  allowPlaintextFtp?: boolean;
}

/** A folder that Rust offered before. A path is never sent with a file or a stream. */
export type FolderChoice = "picked" | { recent: number };

export interface EnqueueFileResult {
  /** The user closed the file picker. */
  cancelled: boolean;
  added: AddUrlResult | null;
}

export interface StreamVariantView {
  id: number;
  width: number | null;
  height: number | null;
  bandwidth: number | null;
  codecs: string | null;
  supported: boolean;
  /** Of the video of a page: what to ask for, what it is, and its size. */
  format?: string;
  label?: string;
  bytes?: number;
}

export interface StreamAudioView {
  id: number;
  name: string;
  language: string | null;
  default: boolean;
}

export interface StreamInspectView {
  supported: boolean;
  reason: string | null;
  drmProtected: boolean;
  kind: string | null;
  variants: StreamVariantView[];
  audio: StreamAudioView[];
  durationMs: number | null;
  estimatedBytes: number | null;
  title?: string;
  /** There are better qualities, but they need FFmpeg. */
  needsFfmpeg?: boolean;
}

/** The video of a page, which yt-dlp loads. `all`: every video of the list that the address names. */
export interface PageVideo {
  format?: string | undefined;
  title?: string | undefined;
  all?: boolean;
}

export interface EnqueueStreamArgs {
  url: string;
  headers?: HeaderDto[];
  /** From `inspectStream`; absent: the best video and the default audio. */
  variantId?: number;
  audioId?: number;
  folder?: FolderChoice;
  filename?: string;
  startPaused?: boolean;
  allowPrivateNetwork?: boolean;
  page?: PageVideo;
}

/** `valid`: unchanged, signed by this installation, and the file matches if one was chosen. */
export interface ReceiptCheckView {
  cancelled: boolean;
  valid: boolean;
  problem: { code: string; message: string } | null;
  signerFingerprint: string | null;
  fileMatches: boolean | null;
  contents: {
    filename: string;
    sourceUrl: string;
    totalBytes: number;
    blake3: string;
    sha256: string | null;
    issuedAt: number;
    completedAt: number | null;
    signatureStatus: SignatureStatus;
  } | null;
}

export interface AppInfoView {
  desktopVersion: string;
  daemonVersion: string | null;
  os: string;
  arch: string;
  portable: boolean;
}

export interface CurlImportView {
  url: string;
  headers: HeaderDto[];
  filename: string | null;
  warnings: string[];
}

export type ThrottleReason = "none" | "manual" | "schedule" | "rtt_bufferbloat";

export interface StatsView {
  countsByState: Record<string, number>;
  countsByCategory: Record<string, number>;
  globalBps: number;
  active: number;
  queued: number;
  effectiveMaxBps?: number | null;
  throttleReason?: ThrottleReason | null;
  meteredStatus?: MeteredStatus;
}

export interface RoutingRuleDto {
  id: string | null;
  priority: number;
  enabled: boolean;
  name: string;
  matchDomainGlob: string | null;
  matchMimeGlob: string | null;
  matchExtGlob: string | null;
  matchUrlRegex: string | null;
  minSizeBytes: number | null;
  maxSizeBytes: number | null;
  targetDir: string;
  filenameTemplate: string;
  category: string;
  priorityMode: "NormalSegmented" | "Sequential" | "HeadTailPreview";
}

export interface RuleTestView {
  matched: boolean;
  ruleId: string | null;
  ruleName: string | null;
  resolvedDestDir: string;
  resolvedFilename: string;
  category: string;
  priorityMode: "NormalSegmented" | "Sequential" | "HeadTailPreview";
  validationError: string | null;
}

export type ScheduleSlot =
  | { mode: "unlimited" }
  | { mode: "paused" }
  | { mode: "cap_bps"; bps: number };

export interface AdaptiveThrottleDto {
  enabled: boolean;
  spikeThresholdMs: number;
  minFloorBps: number;
  detectFullscreen: boolean;
}

export interface ScheduleConfigDto {
  enabled: boolean;
  slots: ScheduleSlot[];
  adaptive: AdaptiveThrottleDto;
}

/** A place in the waiting line. */
export type LinePlace = "first" | "last" | { before: string };

/** What a torrent does beside loading its bytes. */
export interface TorrentView {
  activity: "idle" | "looking_for_peers" | "fetching_details" | "downloading" | "sharing";
  uploadedBytes: number;
  /** The sharing ends there. `0`: nothing is shared. */
  shareGoalBytes: number;
}

export interface DownloadRow {
  id: string;
  state: DownloadState;
  url: string;
  filename: string;
  destDir: string;
  totalBytes: number | null;
  downloadedBytes: number;
  category: string;
  priorityMode?: "NormalSegmented" | "Sequential" | "HeadTailPreview";
  filePresence: FilePresence;
  errorCode: string | null;
  errorMessage?: string | null;
  createdAt: number;
  updatedAt: number;
  completedAt: number | null;
  /** Set while the daemon itself paused the download and will resume it. */
  pauseReason?: "metered" | null;
  /** The id of its named queue; nothing for the main one. */
  queue?: string | null;
  /** Whether it is extracted when it is complete, if the user chose that for this download. */
  extract?: boolean | null;
  /** Its number in the waiting line, from 1 on. */
  linePlace?: number | null;
  /** Its own speed limit in bytes per second. */
  maxBps?: number | null;
  /** Nothing: it is no torrent. */
  torrent?: TorrentView | null;
  // Live telemetry overlays patched from ProgressBatch (never written to DB)
  speedBps?: number;
  etaSecs?: number | null;
  protocol?: string;
}

export interface SegmentViewDto {
  segmentId: number;
  startOffset: number;
  endOffset: number;
  verifiedCursor: number;
  state: SegmentState;
  speedBps: number;
}

export interface PeerView {
  addr: string;
  bytesDownloaded: number;
  bytesUploaded: number;
  connected: boolean;
  evicted: boolean;
}

export interface WebSeedView {
  host: string;
  bytesDownloaded: number;
  evicted: boolean;
}

export interface DownloadPeersView {
  id: string;
  isTorrent: boolean;
  peerCount: number;
  peers: PeerView[];
  peersRedacted: boolean;
  bytesFromPeers: number;
  bytesFromWebseeds: number;
  webseeds: WebSeedView[];
}

export interface DownloadDetailView {
  summary: DownloadRow;
  finalPath: string | null;
  finalUrl: string | null;
  referrerUrl: string | null;
  sourceTitle: string | null;
  acceptRanges: boolean;
  etag: string | null;
  lastModified: string | null;
  contentType: string | null;
  computedBlake3: string | null;
  computedSha256: string | null;
  expectedChecksumAlgo: string | null;
  expectedChecksumHex: string | null;
  tags: string[];
  notes: string;
  errorMessage: string | null;
  protocol: string | null;
  motwMechanism: string | null;
  /** Names only; the values stay in the daemon. */
  requestHeaderNames?: string[];
  handoff?: HandoffView | null;
  /** Checks and actions after the download; absent if there were none. */
  postprocStatus?: string | null;
  postprocMessage?: string | null;
  signature?: SignatureView | null;
  segments: SegmentViewDto[];
}

export type SignatureStatus = "none" | "verified" | "not_verified" | "unsupported" | "failed";

/** Result of a minisign check. */
export interface SignatureView {
  status: SignatureStatus;
  keyId: string | null;
  keyName: string | null;
  trustedComment: string | null;
}

/** A minisign key that the user approved. */
export interface SigningKey {
  id: string;
  name: string;
  publicKey: string;
  createdAt: number;
}

/** The saved remote that took a download over. */
export interface HandoffView {
  remoteLabel: string;
  remoteDownloadId: string;
  handedOffAt: number;
}

/** A saved remote daemon. Its API key is in the credential store and never comes back. */
export interface SavedRemote {
  id: string;
  label: string;
  url: string;
  pinSha256: string | null;
  createdAt: number;
}

export interface HandoffResult {
  handoff: HandoffView;
  /** Names of the request headers that were not sent. */
  withheldHeaders: string[];
}

export interface SegmentProgressView {
  id: number;
  start: number;
  end: number;
  cursor: number;
  bps: number;
}

export interface InspectedSegmentsPayload {
  id: string;
  totalBytes: number | null;
  speedBps: number;
  protocol: string;
  segments: SegmentProgressView[];
}

export interface VerifyView {
  matched: boolean;
  algo: ChecksumAlgo;
  computedHex: string;
  blake3Hex: string;
  signature?: SignatureView | null;
}

export interface RefreshView {
  id: string;
  verifiedBy: RefreshVerificationMethod;
  state: DownloadState;
}

export interface RelinkView {
  id: string;
  filePresence: FilePresence;
  finalPath: string;
}

export interface SettingsViewDto {
  defaultDestDir: string;
  maxConcurrentDownloads: number;
  defaultMaxConnsPerDownload: number;
  writeBufferMb: number;
  globalMaxBps: number | null;
  http3Mode: Http3Mode;
  overwriteExisting: boolean;
  sqliteSynchronousFull: boolean;
  pauseOnMetered: boolean;
  keepAwake: boolean;
  /** Used when a new download does not fit in its normal folder. */
  overflowDir?: string | null;
  /** Beside the main queue. */
  queues?: QueueDto[];
  /** Torrent, Metalink and link files in this folder are added. */
  watchDir?: string | null;
}

/** A named queue. Both or none of the hours are set. */
export interface QueueDto {
  id: string;
  name: string;
  maxConcurrent: number;
  maxBps: number | null;
  startHour: number | null;
  endHour: number | null;
  enabled: boolean;
}

export interface SettingsPatchDto {
  defaultDestDir?: string;
  maxConcurrentDownloads?: number;
  defaultMaxConnsPerDownload?: number;
  writeBufferMb?: number;
  globalMaxBps?: number | null;
  http3Mode?: Http3Mode;
  overwriteExisting?: boolean;
  sqliteSynchronousFull?: boolean;
  pauseOnMetered?: boolean;
  keepAwake?: boolean;
  overflowDir?: string | null;
  queues?: QueueDto[];
  watchDir?: string | null;
}

export interface BasketItemView {
  id: string;
  label: string;
  state: DownloadState;
}

export interface BasketRecentView {
  items: BasketItemView[];
  globalBps: number;
  isWayland: boolean;
  theme: ThemePref;
}

export interface DownloadListView {
  items: DownloadRow[];
  nextCursor: string | null;
}

export interface SearchHistoryView {
  items: DownloadRow[];
  totalEstimate: number;
  elapsedMs: number;
}

export interface AddUrlResult {
  id: string;
  state: DownloadState;
  duplicateOf: string | null;
}

export interface PortableStatus {
  portable: boolean;
  dataDir: string | null;
  daemonPortable: boolean | null;
  modeMismatch: boolean;
  platform: string;
  webviewCacheCaveat: boolean;
  caveat: string | null;
}

export interface UpdateCheckView {
  currentVersion: string;
  latestVersion: string | null;
  updateAvailable: boolean;
  releasedAt: string | null;
  notes: string | null;
  sha256: string | null;
  sizeBytes: number | null;
  keyStatus: string;
  message: string;
}

export interface NativeHostStatusRowView {
  browser: string;
  state: "absent" | "installed" | "stale" | "foreign" | "unsupported_sandbox";
  detail: string;
  hostPath: string | null;
  mode: string | null;
  manifestPath: string | null;
  registryKey: string | null;
  onThisComputer: boolean;
  /** Where the extension comes from. `none`: there is none yet, so connecting would do nothing. */
  extension: "store" | "manual" | "none";
  /** When the extension last reached Downdeck. Without it, the browser is only prepared. */
  lastContactMs: number | null;
  sharedWith: string[];
}

export interface NativeHostPlanView {
  mode: string;
  hostTargetPath: string;
  actions: string[];
  replacesExisting: string[];
  skippedForeign: string[];
  unsupportedSandboxes: string[];
  applied: boolean;
}

export type ConnectionState =
  | { state: "starting" }
  | { state: "connected"; daemonVersion: string; portable: boolean }
  | { state: "disconnected"; reason: string };

export interface ProgressItemView {
  id: string;
  downloadedBytes: number;
  totalBytes: number | null;
  speedBps: number;
  etaSecs: number | null;
  activeWorkers: number;
  protocol: string;
}

export interface ProgressPayload {
  seq: number;
  tsMs: number;
  globalBps: number;
  items: ProgressItemView[];
}

export type DiscreteEventView =
  | { type: "state_changed"; id: string; from: DownloadState; to: DownloadState; tsMs: number }
  | { type: "smart_refresh_required"; downloadId: string; originalUrl: string; filename: string }
  | { type: "media_preview_ready"; id: string }
  | { type: "completed"; id: string; totalBytes: number; blake3Hex: string }
  /** Checks, an extraction or a conversion: how it goes. */
  | { type: "actions_changed"; id: string; status: string; message: string | null }
  /** Another window has deleted it. */
  | { type: "removed"; id: string }
  | { type: "download_failed"; id: string; code: string; message: string; retryable: boolean }
  | {
      type: "rule_applied";
      id: string;
      /** `null` for the overflow folder, which is not a rule. */
      ruleId: string | null;
      ruleName: string | null;
      category: string;
    };

export interface ResyncPayload {
  items: DownloadRow[];
  nextCursor: string | null;
  stats: StatsView;
}

export interface CommandError {
  kind: string;
  message: string;
  status?: number;
  code?: string;
  retryable?: boolean;
}

export interface DiskSpaceView {
  availableBytes: number;
  fsKind: string;
  lowSpace: boolean;
}

export type QueueFilter =
  | "All"
  | "Active"
  | "Queued"
  | "Paused"
  | "AwaitingRefresh"
  | "Completed"
  | "Failed"
  | "Cancelled";

export interface ColumnDef {
  id: ColumnId;
  label: string;
  numeric?: boolean;
  sortField?: string;
  minWidth: number;
}

export const ALL_COLUMNS: ColumnDef[] = [
  { id: "select", label: "", minWidth: 36 },
  { id: "filename", label: "Name", sortField: "filename", minWidth: 140 },
  { id: "status", label: "Status", sortField: "state", minWidth: 140 },
  { id: "speed", label: "Speed", numeric: true, sortField: "speedBps", minWidth: 78 },
  { id: "eta", label: "Time left", numeric: true, minWidth: 76 },
  { id: "size", label: "Size", numeric: true, sortField: "totalBytes", minWidth: 78 },
  { id: "added", label: "Added", numeric: true, sortField: "createdAt", minWidth: 84 },
  { id: "category", label: "Type", sortField: "category", minWidth: 76 },
  { id: "protocol", label: "Protocol", minWidth: 72 },
  { id: "destDir", label: "Folder", minWidth: 120 },
];

export const DEFAULT_COLUMN_PREFS: ColumnPref[] = [
  { id: "select", width: 36, visible: true },
  { id: "filename", width: 280, visible: true },
  { id: "status", width: 184, visible: true },
  { id: "speed", width: 92, visible: true },
  { id: "eta", width: 88, visible: true },
  { id: "size", width: 92, visible: true },
  { id: "added", width: 104, visible: true },
  { id: "category", width: 104, visible: false },
  { id: "protocol", width: 76, visible: false },
  { id: "destDir", width: 200, visible: false },
];

// ============================================================================
// Phase 4 M4.4 — Sidecars, Automation, Extract, Preview, Power, Clipboard
// ============================================================================

export type SessionPowerAction = "none" | "sleep" | "shutdown";

export interface SidecarStatusDto {
  name: string;
  installed: boolean;
  path?: string | null;
  sha256_hex?: string | null;
  variant?: string | null;
  origin?: string | null;
  version?: string | null;
  license_disclosure: string;
  managed_install: boolean;
  minimum_version?: string | null;
  below_minimum: boolean;
  previous_version?: string | null;
  /** Set while the daemon loads and checks it. */
  installing?: SidecarProgressDto | null;
}

export interface SidecarProgressDto {
  done_bytes: number;
  total_bytes?: number | null;
}

export interface SidecarUpdateDto {
  installed?: string | null;
  latest: string;
  minimum?: string | null;
  update_available: boolean;
  download_bytes: number;
}

export interface PostProcSettingsDto {
  sibling_checksum_autofetch: boolean;
  auto_extract: boolean;
  delete_archive_after_extract: boolean;
  av: { enabled: boolean; engine: string; executable?: string | null };
  virustotal_enabled: boolean;
  hook: { enabled: boolean; executable: string; args_template: string[]; timeout_secs: number };
  webhooks: Array<{
    name: string;
    enabled: boolean;
    template: string;
    bearer_secret_label?: string | null;
    telegram_chat_id?: string | null;
  }>;
}

export interface VaultConfiguredView {
  virustotal_api_key: boolean;
  webhooks: string[];
  archive_passwords: string[];
  s3_access_key: boolean;
  s3_secret_key: boolean;
  hf_token: boolean;
  github_token: boolean;
  ssh_private_key: boolean;
  ssh_passphrase: boolean;
  sftp_password: boolean;
  ftp_password: boolean;
  proxy_password: boolean;
  /** The sites with a stored login, such as `https://files.example`. */
  site_logins: string[];
  memory_only: boolean;
}

// ============================================================================
// Phase 5 M5.4 — DoH, NIC Binding, VPN Kill-Switch & Multi-Protocol DTOs
// ============================================================================

export type DnsModeDto = "system" | "cloudflare" | "quad9" | "custom";

/** Without its password, which is in the vault. */
export interface ProxySettingsDto {
  scheme: "http" | "https" | "socks5" | "socks5h";
  host: string;
  port: number;
  username?: string | null;
}

export interface NetworkSettingsDto {
  dns_mode: DnsModeDto;
  doh_endpoint?: string | null;
  /** Missing when it is empty. */
  doh_bootstrap_ips?: string[];
  bind_interface?: string | null;
  vpn_kill_switch: boolean;
  proxy?: ProxySettingsDto | null;
  /** Torrents do not ask the public table of peers. */
  no_dht?: boolean;
}

export interface NetworkInterfaceDto {
  name: string;
  friendly_name: string;
  index: number;
  ipv6_index: number;
  ips: string[];
  is_up: boolean;
  is_loopback: boolean;
}

export interface SftpApproveHostKeyResponse {
  host: string;
  port: number;
  sha256_fingerprint: string;
}

export interface PostProcSettingsView {
  settings: PostProcSettingsDto;
  vault_configured: VaultConfiguredView;
}

/** What to make of a complete video or sound file. */
export type MediaRecipe =
  | { kind: "mp3" }
  | { kind: "mp4" }
  | { kind: "cut"; start_secs: number; end_secs: number }
  /** Ends the work on the file. Before the download is complete: does not extract it. */
  | { kind: "stop" };

export interface ExtractDownloadResponse {
  format: string;
  files_extracted: number;
  bytes_written: number;
  motw_applied: number;
  unwrapped_root?: string | null;
  archive_deleted: boolean;
}

export interface PowerCountdownPayload {
  action: "sleep" | "shutdown";
  countdownSecs: number;
}
