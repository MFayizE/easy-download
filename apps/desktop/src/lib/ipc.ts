import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AddUrlResult,
  BasketRecentView,
  ChecksumAlgo,
  ConnectionState,
  DiscreteEventView,
  DownloadDetailView,
  DownloadListView,
  DownloadState,
  FilePresence,
  HealthView,
  InspectedSegmentsPayload,
  NativeHostPlanView,
  NativeHostStatusRowView,
  PortableStatus,
  ProgressPayload,
  RefreshView,
  RelinkView,
  ResyncPayload,
  RoutingRuleDto,
  RuleTestView,
  ScheduleConfigDto,
  SearchHistoryView,
  SettingsPatchDto,
  SettingsViewDto,
  StatsView,
  UiPreferencesPatch,
  UiPreferencesView,
  UpdateCheckView,
  VerifyView,
} from "./types";

export const api = {
  getHealth: () => invoke<HealthView>("get_health"),
  getStats: () => invoke<StatsView>("get_stats"),
  getConnectionState: () => invoke<ConnectionState>("get_connection_state"),
  retryDaemon: () => invoke<ConnectionState>("retry_daemon"),
  listDownloads: (args?: {
    state?: DownloadState;
    category?: string;
    limit?: number;
    cursor?: string;
  }) => invoke<DownloadListView>("list_downloads", { args: args ?? null }),
  searchHistory: (args: {
    query: string;
    presence?: FilePresence;
    limit?: number;
    offset?: number;
  }) => invoke<SearchHistoryView>("search_history", { args }),
  addUrl: (args: { url: string; destDir?: string; startPaused?: boolean }) =>
    invoke<AddUrlResult>("add_url", { args }),
  pauseDownload: (id: string) => invoke<void>("pause_download", { args: { id } }),
  resumeDownload: (id: string, restartFromZero = false) =>
    invoke<void>("resume_download", { args: { id, restartFromZero } }),
  cancelDownload: (id: string, deletePartial = true) =>
    invoke<void>("cancel_download", { args: { id, deletePartial } }),
  deleteDownload: (id: string, deleteFile = false) =>
    invoke<void>("delete_download", { args: { id, deleteFile } }),
  getDownloadDetail: (id: string) => invoke<DownloadDetailView>("get_download_detail", { args: { id } }),
  verifyDownload: (args: { id: string; algo?: ChecksumAlgo; expectedHex?: string }) =>
    invoke<VerifyView>("verify_download", { args }),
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
  onExternalUrls: (cb: (urls: string[]) => void): Promise<UnlistenFn> =>
    listen<string[]>("external-urls", (e) => cb(e.payload)),
};
