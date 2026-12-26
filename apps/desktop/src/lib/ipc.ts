import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AddUrlArgs,
  AddUrlResult,
  AppInfoView,
  ArrangeProgressArgs,
  BasketRecentView,
  ChecksumAlgo,
  ConnectionState,
  CurlImportView,
  DiscreteEventView,
  DiskSpaceView,
  DownloadDetailView,
  DownloadDiagnostics,
  DownloadPeersView,
  DownloadListView,
  DownloadState,
  EnqueueFileResult,
  EnqueueStreamArgs,
  ExtractDownloadResponse,
  FilePresence,
  FinishSaveArgs,
  FolderChoice,
  HandoffResult,
  HeaderDto,
  InspectedSegmentsPayload,
  LinePlace,
  MediaRecipe,
  NativeHostPlanView,
  NativeHostStatusRowView,
  NetworkInterfaceDto,
  NetworkSettingsDto,
  PortableStatus,
  PostProcSettingsDto,
  PostProcSettingsView,
  PowerCountdownPayload,
  ProgressPayload,
  ProgressWindowView,
  ReceiptCheckView,
  RefreshView,
  RelinkView,
  ResyncPayload,
  RoutingRuleDto,
  RuleTestView,
  SavedRemote,
  SigningKey,
  ScheduleConfigDto,
  SavePromptView,
  SearchHistoryView,
  SessionPowerAction,
  SettingsPatchDto,
  SettingsViewDto,
  SftpApproveHostKeyResponse,
  SidecarStatusDto,
  SidecarUpdateDto,
  StartupView,
  StatsView,
  StreamInspectView,
  ThemePref,
  UiPreferencesPatch,
  UiPreferencesView,
  UpdateCheckView,
  VerifyView,
} from "./types";

export const api = {
  getStats: () => invoke<StatsView>("get_stats"),
  getDiskSpace: () => invoke<DiskSpaceView>("get_disk_space"),
  getConnectionState: () => invoke<ConnectionState>("get_connection_state"),
  retryDaemon: () => invoke<ConnectionState>("retry_daemon"),
  listDownloads: (args?: {
    /** None: every state. */
    states?: DownloadState[];
    category?: string;
    /** Only downloads that are known to be at least this large. */
    minBytes?: number;
    createdAfterMs?: number;
    limit?: number;
    cursor?: string;
  }) => invoke<DownloadListView>("list_downloads", { args: args ?? null }),
  searchHistory: (args: {
    query: string;
    presence?: FilePresence;
    limit?: number;
    offset?: number;
  }) => invoke<SearchHistoryView>("search_history", { args }),
  addUrl: (args: AddUrlArgs) => invoke<AddUrlResult>("add_url", { args }),
  parseCurlCommand: (command: string) =>
    invoke<CurlImportView>("parse_curl_command", { args: { command } }),
  getRecentFolders: () => invoke<string[]>("get_recent_folders"),
  getDownloadDiagnostics: (id: string) =>
    invoke<DownloadDiagnostics>("get_download_diagnostics", { args: { id } }),
  pauseDownload: (id: string) => invoke<void>("pause_download", { args: { id } }),
  /** `queue`: moves it there first. `default` is the main queue. */
  resumeDownload: (id: string, restartFromZero = false, queue?: string) =>
    invoke<void>("resume_download", {
      args: { id, restartFromZero, ...(queue !== undefined && { queue }) },
    }),
  /** Only a new place starts the download, when there is room. A ratio shares a complete torrent. */
  changeDownload: (id: string, change: { place?: LinePlace; maxBps?: number; seedRatio?: number }) =>
    invoke<void>("resume_download", { args: { id, ...change } }),
  cancelDownload: (id: string, deletePartial = true) =>
    invoke<void>("cancel_download", { args: { id, deletePartial } }),
  deleteDownload: (id: string, deleteFile = false) =>
    invoke<void>("delete_download", { args: { id, deleteFile } }),
  /** Fails with status 422, and changes nothing, when no recycle bin can take the files. */
  trashDownload: (id: string) => invoke<void>("delete_download", { args: { id, trash: true } }),
  getDownloadPeers: (id: string) =>
    invoke<DownloadPeersView>("get_download_peers", { args: { id } }),
  getDownloadDetail: (id: string) => invoke<DownloadDetailView>("get_download_detail", { args: { id } }),
  verifyDownload: (args: {
    id: string;
    algo?: ChecksumAlgo;
    expectedHex?: string;
    checkSignature?: boolean;
  }) => invoke<VerifyView>("verify_download", { args }),
  refreshDownload: (args: { id: string; newUrl: string; referrerUrl?: string }) =>
    invoke<RefreshView>("refresh_download", { args }),
  relinkDownload: (args: { id: string; newPath: string; verifyBlake3?: boolean }) =>
    invoke<RelinkView>("relink_download", { args }),
  revealInFolder: (id: string) => invoke<void>("reveal_in_folder", { args: { id } }),
  openFile: (id: string) => invoke<void>("open_file", { args: { id } }),
  pickFile: () => invoke<{ path: string | null }>("pick_file"),
  getSettings: () => invoke<SettingsViewDto>("get_settings"),
  updateSettings: (patch: SettingsPatchDto) => invoke<SettingsViewDto>("update_settings", { patch }),
  listRules: () => invoke<RoutingRuleDto[]>("list_rules"),
  createRule: (rule: RoutingRuleDto) => invoke<RoutingRuleDto>("create_rule", { rule }),
  updateRule: (id: string, rule: RoutingRuleDto) =>
    invoke<RoutingRuleDto>("update_rule", { args: { id, rule } }),
  deleteRule: (id: string) => invoke<void>("delete_rule", { args: { id } }),
  testRoutingRule: (args: {
    url: string;
    mime?: string;
    filename?: string;
    sizeBytes?: number;
    candidateRule?: RoutingRuleDto;
  }) => invoke<RuleTestView>("test_routing_rule", { args }),
  getSchedule: () => invoke<ScheduleConfigDto>("get_schedule"),
  updateSchedule: (schedule: ScheduleConfigDto) =>
    invoke<ScheduleConfigDto>("update_schedule", { schedule }),
  setInspectedDownload: (id: string | null) =>
    invoke<void>("set_inspected_download", { args: { id } }),
  toggleDropBasket: () => invoke<boolean>("toggle_drop_basket"),
  closeDropBasket: () => invoke<void>("close_drop_basket"),
  getBasketRecent: () => invoke<BasketRecentView>("get_basket_recent"),
  // The window that asks where to save browser downloads (`save` only).
  getSavePrompt: () => invoke<SavePromptView>("get_save_prompt"),
  pickSaveFolder: () => invoke<{ path: string | null }>("pick_save_folder"),
  finishSavePrompt: (args: FinishSaveArgs) => invoke<void>("finish_save_prompt", { args }),
  discardSavePrompt: () => invoke<void>("discard_save_prompt"),
  // The window with the progress of new downloads (`progress` only).
  getProgressWindow: () => invoke<ProgressWindowView>("get_progress_window"),
  arrangeProgressWindow: (args: ArrangeProgressArgs) =>
    invoke<void>("arrange_progress_window", { args }),
  setProgressOptions: (args: { closeWhenDone?: boolean; show?: boolean }) =>
    invoke<void>("set_progress_options", { args }),
  /** Takes one download out of the window. `null` closes it. The downloads go on. */
  dismissProgress: (id: string | null) => invoke<void>("dismiss_progress", { args: { id } }),
  openDowndeck: () => invoke<void>("open_downdeck"),
  setSpeedLimit: (maxBps: number | null) => invoke<void>("set_speed_limit", { args: { maxBps } }),
  pauseAll: () => invoke<{ affected: number }>("pause_all"),
  resumeAll: () => invoke<{ affected: number }>("resume_all"),
  pickDirectory: () => invoke<{ path: string | null }>("pick_directory"),
  getPortableStatus: () => invoke<PortableStatus>("get_portable_status"),
  getUiPreferences: () => invoke<UiPreferencesView>("get_ui_preferences"),
  updateUiPreferences: (patch: UiPreferencesPatch) =>
    invoke<UiPreferencesView>("update_ui_preferences", { patch }),
  takePendingUrls: () => invoke<string[]>("take_pending_urls"),
  checkForUpdates: () => invoke<UpdateCheckView>("check_for_updates"),
  downloadUpdate: () => invoke<AddUrlResult>("download_update"),
  openDownloadedUpdate: () => invoke<void>("open_downloaded_update"),
  nativeHostStatus: (browsers?: string[]) =>
    invoke<NativeHostStatusRowView[]>("native_host_status", {
      args: browsers ? { browsers } : null,
    }),
  nativeHostInstallPlan: (browsers?: string[]) =>
    invoke<NativeHostPlanView>("native_host_install_plan", {
      args: browsers ? { browsers } : null,
    }),
  nativeHostInstall: (args: {
    browsers?: string[];
    forceReplaceForeign?: boolean;
    confirmed: boolean;
  }) => invoke<NativeHostPlanView>("native_host_install", { args }),
  nativeHostUninstall: (args: { browsers?: string[]; confirmed: boolean }) =>
    invoke<NativeHostPlanView>("native_host_uninstall", { args }),

  openLogFolder: () => invoke<void>("open_log_folder"),
  openExtensionFolder: () => invoke<{ path: string }>("open_extension_folder"),
  openReleasePage: (version: string) => invoke<void>("open_release_page", { args: { version } }),
  openExtensionStore: (browser: string) => invoke<void>("open_extension_store", { args: { browser } }),

  // Phase 4 M4.4 commands
  listSidecars: () => invoke<SidecarStatusDto[]>("list_sidecars"),
  installSidecar: (args: {
    name: string;
    variant: string;
    licenseAccepted: boolean;
    version?: string;
  }) => invoke<SidecarStatusDto>("install_sidecar", { args }),
  approveSidecarPath: (args: { name: string; path: string; variant?: string }) =>
    invoke<SidecarStatusDto>("approve_sidecar_path", { args }),
  removeSidecar: (name: string) => invoke<void>("remove_sidecar", { args: { name } }),
  checkSidecarUpdate: (name: string) =>
    invoke<SidecarUpdateDto>("check_sidecar_update", { args: { name } }),
  rollbackSidecar: (name: string) =>
    invoke<SidecarStatusDto>("rollback_sidecar", { args: { name } }),
  getPostprocSettings: () => invoke<PostProcSettingsView>("get_postproc_settings"),
  updatePostprocSettings: (settings: PostProcSettingsDto) =>
    invoke<PostProcSettingsView>("update_postproc_settings", { settings }),
  vaultSetSecret: (args: { kind: string; secret: string; label?: string }) =>
    invoke<void>("vault_set_secret", { args }),
  vaultDeleteSecret: (args: { kind: string; label?: string }) =>
    invoke<void>("vault_delete_secret", { args }),
  /**
   * Answers at once; the event `actions_changed` tells how it goes. A download that is not
   * complete is extracted as soon as it is.
   */
  extractDownload: (args: { id: string; password?: string; deleteArchive?: boolean }) =>
    invoke<ExtractDownloadResponse>("extract_download", { args }),
  workOnMedia: (id: string, media: MediaRecipe) =>
    invoke<ExtractDownloadResponse>("extract_download", { args: { id, media } }),
  previewMedia: (id: string) => invoke<void>("preview_media", { args: { id } }),
  setPowerAction: (action: SessionPowerAction) =>
    invoke<{ action: SessionPowerAction }>("set_power_action", { args: { action } }),
  triggerPowerActionNow: (action: "sleep" | "shutdown") =>
    invoke<void>("trigger_power_action_now", { args: { action } }),
  setClipboardMonitor: (enabled: boolean) =>
    invoke<boolean>("set_clipboard_monitor", { args: { enabled } }),
  getStartWithComputer: () => invoke<StartupView>("get_start_with_computer"),
  setStartWithComputer: (enabled: boolean) =>
    invoke<StartupView>("set_start_with_computer", { args: { enabled } }),

  // Phase 5 M5.4 commands (main window only; never drop-basket)
  getNetworkSettings: () => invoke<NetworkSettingsDto>("get_network_settings"),
  updateNetworkSettings: (settings: NetworkSettingsDto) =>
    invoke<NetworkSettingsDto>("update_network_settings", { settings }),
  listNetworkInterfaces: () => invoke<NetworkInterfaceDto[]>("list_network_interfaces"),
  approveSftpHostKey: (args: { host: string; port?: number; keyOpenssh: string }) =>
    invoke<SftpApproveHostKeyResponse>("approve_sftp_host_key", { args }),
  enqueueMetalink: (args: {
    xmlOrUrl: string;
    destDir?: string;
    allowPrivateNetwork?: boolean;
  }) => invoke<AddUrlResult>("enqueue_metalink", { args }),
  enqueueTorrent: (args: {
    magnetOrTorrentB64: string;
    destDir?: string;
    selectedFiles?: number[];
    seedRatio?: number;
    allowLanPeers?: boolean;
    allowPrivateNetwork?: boolean;
  }) => invoke<AddUrlResult>("enqueue_torrent", { args }),

  // Phase 7 M7.4b commands (main window only; never drop-basket)
  listRemotes: () => invoke<SavedRemote[]>("list_remotes"),
  addRemote: (args: { label: string; url: string; pinSha256?: string; apiKey: string }) =>
    invoke<SavedRemote>("add_remote", { args }),
  deleteRemote: (id: string) => invoke<void>("delete_remote", { args: { id } }),
  handoffDownload: (args: { id: string; remoteId: string; sendHeaders: boolean }) =>
    invoke<HandoffResult>("handoff_download", { args }),

  // Phase 7 M7.5 commands (main window only; never drop-basket)
  listSigningKeys: () => invoke<SigningKey[]>("list_signing_keys"),
  addSigningKey: (args: { name: string; publicKey: string }) =>
    invoke<SigningKey>("add_signing_key", { args }),
  deleteSigningKey: (id: string) => invoke<void>("delete_signing_key", { args: { id } }),
  /** Rust asks for the file name. `false`: the user closed the dialog. */
  exportReceipt: (id: string) => invoke<boolean>("export_receipt", { args: { id } }),

  // Phase 8 M8.2 commands (main window only; never drop-basket). Rust opens every file picker.
  getAppInfo: () => invoke<AppInfoView>("get_app_info"),
  enqueueTorrentFile: (folder?: FolderChoice) =>
    invoke<EnqueueFileResult>("enqueue_torrent_file", { args: folder ? { folder } : {} }),
  enqueueMetalinkFile: (folder?: FolderChoice) =>
    invoke<EnqueueFileResult>("enqueue_metalink_file", { args: folder ? { folder } : {} }),
  /** `page`: the address is a page with a video, and not the stream itself. */
  inspectStream: (args: {
    url: string;
    headers?: HeaderDto[];
    allowPrivateNetwork?: boolean;
    page?: boolean;
  }) => invoke<StreamInspectView>("inspect_stream", { args }),
  enqueueStream: (args: EnqueueStreamArgs) => invoke<AddUrlResult>("enqueue_stream", { args }),
  verifyReceiptFile: (checkFile = false) =>
    invoke<ReceiptCheckView>("verify_receipt_file", { args: { checkFile } }),

  onProgress: (cb: (payload: ProgressPayload) => void): Promise<UnlistenFn> =>
    listen<ProgressPayload>("progress", (e) => cb(e.payload)),
  onSegments: (cb: (payload: InspectedSegmentsPayload) => void): Promise<UnlistenFn> =>
    listen<InspectedSegmentsPayload>("segments", (e) => cb(e.payload)),
  onDownloadEvent: (cb: (event: DiscreteEventView) => void): Promise<UnlistenFn> =>
    listen<DiscreteEventView>("download-event", (e) => cb(e.payload)),
  onResync: (cb: (payload: ResyncPayload) => void): Promise<UnlistenFn> =>
    listen<ResyncPayload>("resync", (e) => cb(e.payload)),
  onConnectionState: (cb: (state: ConnectionState) => void): Promise<UnlistenFn> =>
    listen<ConnectionState>("daemon-connection", (e) => cb(e.payload)),
  onSilentModeChanged: (cb: (silent: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("silent-mode-changed", (e) => cb(e.payload)),
  onAskWhereToSaveChanged: (cb: (ask: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("ask-where-to-save-changed", (e) => cb(e.payload)),
  onSavePromptChanged: (cb: () => void): Promise<UnlistenFn> =>
    listen("save-prompt-changed", () => cb()),
  onProgressWindowChanged: (cb: () => void): Promise<UnlistenFn> =>
    listen("progress-window-changed", () => cb()),
  onShowProgressChanged: (cb: (show: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("show-progress-changed", (e) => cb(e.payload)),
  onThemeChanged: (cb: (theme: ThemePref) => void): Promise<UnlistenFn> =>
    listen<ThemePref>("theme-changed", (e) => cb(e.payload)),
  onExternalUrls: (cb: (urls: string[]) => void): Promise<UnlistenFn> =>
    listen<string[]>("external-urls", (e) => cb(e.payload)),
  onPowerCountdown: (cb: (payload: PowerCountdownPayload) => void): Promise<UnlistenFn> =>
    listen<PowerCountdownPayload>("power-countdown", (e) => cb(e.payload)),
  onClipboardUrl: (cb: (payload: { url: string }) => void): Promise<UnlistenFn> =>
    listen<{ url: string }>("clipboard-url", (e) => cb(e.payload)),
};
