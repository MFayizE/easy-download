<script lang="ts">
  import { onMount } from "svelte";
  import type { Deck } from "../deck.svelte";
  import { api } from "../ipc";
  import type { Notices } from "../notices.svelte";
  import type { Preferences } from "../preferences.svelte";
  import type {
    PortableStatus,
    RoutingRuleDto,
    ScheduleConfigDto,
    SettingsViewDto,
  } from "../types";
  import SettingsModal, { type SettingsTab } from "./SettingsModal.svelte";

  let {
    tab,
    deck,
    prefs,
    notices,
    portable,
    onClose,
  }: {
    tab: SettingsTab;
    deck: Deck;
    prefs: Preferences;
    notices: Notices;
    portable: PortableStatus | null;
    onClose: () => void;
  } = $props();

  let settings = $state<SettingsViewDto>({
    defaultDestDir: "",
    maxConcurrentDownloads: 4,
    defaultMaxConnsPerDownload: 8,
    writeBufferMb: 16,
    globalMaxBps: null,
    http3Mode: "auto",
    overwriteExisting: false,
    sqliteSynchronousFull: false,
    pauseOnMetered: false,
  });
  let rules = $state<RoutingRuleDto[]>([]);
  let schedule = $state<ScheduleConfigDto>({
    enabled: false,
    slots: Array.from({ length: 168 }, () => ({ mode: "unlimited" })),
    adaptive: {
      enabled: false,
      spikeThresholdMs: 50,
      minFloorBps: 256 * 1024,
      detectFullscreen: false,
    },
  });

  const readRules = async () => {
    rules = await api.listRules();
  };

  onMount(async () => {
    try {
      [settings, rules, schedule] = await Promise.all([
        api.getSettings(),
        api.listRules(),
        api.getSchedule(),
      ]);
    } catch {
      notices.show("The settings could not be read from the daemon.", "err");
    }
  });
</script>

<SettingsModal
  open
  initialTab={tab}
  {settings}
  silentMode={prefs.silentMode}
  {portable}
  {rules}
  {schedule}
  {onClose}
  onSaveSettings={async (patch) => {
    settings = await api.updateSettings(patch);
    await deck.loadStats();
  }}
  onToggleSilentMode={(silentMode) => prefs.update({ silentMode })}
  onPickDirectory={async () => (await api.pickDirectory()).path}
  onCreateRule={async (rule) => {
    await api.createRule(rule);
    await readRules();
  }}
  onUpdateRule={async (id, rule) => {
    await api.updateRule(id, rule);
    await readRules();
  }}
  onDeleteRule={async (id) => {
    await api.deleteRule(id);
    await readRules();
  }}
  onTestRule={api.testRoutingRule}
  onSaveSchedule={async (next) => {
    schedule = await api.updateSchedule(next);
    await deck.loadStats();
  }}
  onCheckUpdates={api.checkForUpdates}
  onDownloadUpdate={async () => {
    await api.downloadUpdate();
    notices.show("The daemon downloads and verifies the update.");
  }}
  onOpenUpdate={async () => {
    await api.openDownloadedUpdate();
  }}
  mediaPlayerPath={prefs.mediaPlayerPath}
  clipboardMonitor={prefs.clipboardMonitor}
  onUpdatePrefs={async ({ mediaPlayerPath, clipboardMonitor }) => {
    if (mediaPlayerPath !== undefined) prefs.update({ mediaPlayerPath });
    if (clipboardMonitor !== undefined) {
      prefs.clipboardMonitor = await api.setClipboardMonitor(clipboardMonitor);
    }
  }}
  onNativeHostStatus={api.nativeHostStatus}
  onNativeHostInstallPlan={api.nativeHostInstallPlan}
  onNativeHostInstall={async (args) => {
    const plan = await api.nativeHostInstall(args);
    notices.show("Browser integration registered.", "ok");
    return plan;
  }}
  onNativeHostUninstall={async (args) => {
    const plan = await api.nativeHostUninstall(args);
    notices.show("Browser integration removed.", "ok");
    return plan;
  }}
/>
