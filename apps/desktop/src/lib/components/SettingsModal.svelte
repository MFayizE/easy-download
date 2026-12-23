<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import type {
    Http3Mode,
    NativeHostPlanView,
    NativeHostStatusRowView,
    PortableStatus,
    RoutingRuleDto,
    RuleTestView,
    ScheduleConfigDto,
    SettingsPatchDto,
    SettingsViewDto,
    UpdateCheckView,
  } from "../types";
  import AutomationTab from "./AutomationTab.svelte";
  import NetworkProtocolsTab from "./NetworkProtocolsTab.svelte";
  import RemotesTab from "./RemotesTab.svelte";
  import RulesEditor from "./RulesEditor.svelte";
  import ScheduleEditor from "./ScheduleEditor.svelte";
  import SidecarsTab from "./SidecarsTab.svelte";
  import SigningKeysTab from "./SigningKeysTab.svelte";

  export type SettingsTab =
    | "general"
    | "network"
    | "rules"
    | "schedule"
    | "sidecars"
    | "automation"
    | "remotes"
    | "signing-keys"
    | "browsers"
    | "about";

  let {
    open,
    initialTab = "general",
    settings,
    silentMode,
    portable,
    rules,
    schedule,
    onClose,
    onSaveSettings,
    onToggleSilentMode,
    onPickDirectory,
    onCreateRule,
    onUpdateRule,
    onDeleteRule,
    onTestRule,
    onSaveSchedule,
    onCheckUpdates,
    onDownloadUpdate,
    onOpenUpdate,
    onNativeHostStatus,
    onNativeHostInstallPlan,
    onNativeHostInstall,
    onNativeHostUninstall,
    mediaPlayerPath = null,
    clipboardMonitor = false,
    onUpdatePrefs,
  }: {
    open: boolean;
    initialTab?: SettingsTab;
    settings: SettingsViewDto;
    silentMode: boolean;
    portable: PortableStatus | null;
    rules: readonly RoutingRuleDto[];
    schedule: ScheduleConfigDto;
    onClose: () => void;
    onSaveSettings: (patch: SettingsPatchDto) => Promise<void>;
    onToggleSilentMode: (silent: boolean) => void;
    onPickDirectory: () => Promise<string | null>;
    onCreateRule: (rule: RoutingRuleDto) => Promise<void>;
    onUpdateRule: (id: string, rule: RoutingRuleDto) => Promise<void>;
    onDeleteRule: (id: string) => Promise<void>;
    onTestRule: (args: {
      url: string;
      mime?: string;
      filename?: string;
      sizeBytes?: number;
      candidateRule?: RoutingRuleDto;
    }) => Promise<RuleTestView>;
    onSaveSchedule: (next: ScheduleConfigDto) => Promise<void>;
    onCheckUpdates?: () => Promise<UpdateCheckView>;
    onDownloadUpdate?: () => Promise<void>;
    onOpenUpdate?: () => Promise<void>;
    onNativeHostStatus?: (browsers?: string[]) => Promise<NativeHostStatusRowView[]>;
    onNativeHostInstallPlan?: (browsers?: string[]) => Promise<NativeHostPlanView>;
    onNativeHostInstall?: (args: {
      browsers?: string[];
      confirmed: boolean;
    }) => Promise<NativeHostPlanView>;
    onNativeHostUninstall?: (args: {
      browsers?: string[];
      confirmed: boolean;
    }) => Promise<NativeHostPlanView>;
    mediaPlayerPath?: string | null;
    clipboardMonitor?: boolean;
    onUpdatePrefs?: (patch: {
      mediaPlayerPath?: string | null;
      clipboardMonitor?: boolean;
    }) => Promise<void>;
  } = $props();

  let activeTab = $state<SettingsTab>("general");
  let destDir = $state("");
  let overflowDir = $state("");
  let maxConcurrent = $state(4);
  let maxConns = $state(8);
  let writeBufferMb = $state(16);
  let globalMaxMb = $state("");
  let pauseOnMetered = $state(false);
  let http3Mode = $state<Http3Mode>("auto");
  let overwriteExisting = $state(false);
  let sqliteFull = $state(false);
  let savedMsg = $state<string | null>(null);
  let saveError = $state<string | null>(null);
  let saving = $state(false);
  let updateStatus = $state<UpdateCheckView | null>(null);
  let checkingUpdates = $state(false);
  let downloadingUpdate = $state(false);
  let updateDownloaded = $state(false);
  let updateError = $state<string | null>(null);
  let browserRows = $state<NativeHostStatusRowView[]>([]);
  let browserBusy = $state(false);
  let browserError = $state<string | null>(null);
  let pendingPlan = $state<NativeHostPlanView | null>(null);
  let pendingAction = $state<"install" | "uninstall" | null>(null);
  let pendingBrowsers = $state<string[] | undefined>(undefined);

  async function refreshBrowserStatus() {
    if (!onNativeHostStatus) return;
    browserBusy = true;
    browserError = null;
    try {
      browserRows = await onNativeHostStatus();
    } catch (err) {
      browserError =
        (err as { message?: string } | null)?.message ??
        "Could not inspect browser integration status.";
    } finally {
      browserBusy = false;
    }
  }

  $effect(() => {
    if (open) {
      updateError = null;
      downloadingUpdate = false;
      updateDownloaded = false;
      browserError = null;
      pendingPlan = null;
      pendingAction = null;
      pendingBrowsers = undefined;
      activeTab = initialTab;
      if (initialTab === "browsers" && onNativeHostStatus) {
        void refreshBrowserStatus();
      }
      destDir = settings.defaultDestDir;
      overflowDir = settings.overflowDir ?? "";
      maxConcurrent = settings.maxConcurrentDownloads;
      maxConns = settings.defaultMaxConnsPerDownload;
      writeBufferMb = settings.writeBufferMb;
      globalMaxMb =
        settings.globalMaxBps !== null ? String(settings.globalMaxBps / 1_000_000) : "";
      http3Mode = settings.http3Mode;
      overwriteExisting = settings.overwriteExisting;
      sqliteFull = settings.sqliteSynchronousFull;
      pauseOnMetered = settings.pauseOnMetered;
      savedMsg = null;
      saveError = null;
    }
  });

  async function submitGeneral(e: SubmitEvent) {
    e.preventDefault();
    saving = true;
    savedMsg = null;
    saveError = null;
    try {
      const capMb = globalMaxMb.trim() ? Number.parseFloat(globalMaxMb.trim()) : null;
      const globalMaxBps =
        capMb !== null && Number.isFinite(capMb) && capMb > 0
          ? Math.round(capMb * 1_000_000)
          : null;
      await onSaveSettings({
        defaultDestDir: destDir.trim(),
        maxConcurrentDownloads: Math.max(1, Math.min(16, maxConcurrent)),
        defaultMaxConnsPerDownload: Math.max(1, Math.min(16, maxConns)),
        writeBufferMb: Math.max(4, Math.min(32, writeBufferMb)),
        globalMaxBps,
        http3Mode,
        overwriteExisting,
        sqliteSynchronousFull: sqliteFull,
        // Newer settings are sent only when they change, so an older daemon gets no field that it
        // does not know.
        ...((overflowDir.trim() || null) !== (settings?.overflowDir ?? null) && {
          overflowDir: overflowDir.trim() || null,
        }),
        ...(pauseOnMetered !== (settings?.pauseOnMetered ?? false) && { pauseOnMetered }),
      });
      savedMsg = "Settings saved.";
    } catch (err) {
      saveError =
        (err as { message?: string } | null)?.message ?? "Could not save the settings.";
    } finally {
      saving = false;
    }
  }
</script>

{#if open}
  <div class="scrim" role="presentation" onclick={onClose}>
    <div
      class="modal"
      role="dialog"
      aria-modal="true"
      aria-label="Settings, routing rules, and scheduler"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <div class="head">
        <h2>Settings</h2>
        <button type="button" class="close-btn" aria-label="Close settings" onclick={onClose}><Icon name="close" size={16} /></button>
      </div>

      <div class="tabs" role="tablist" aria-label="Settings sections">
        {#each [
          { id: "general", label: "General & Network" },
          { id: "network", label: "DoH, VPN & Protocols" },
          { id: "rules", label: "Routing Rules" },
          { id: "schedule", label: "Scheduler & Throttling" },
          { id: "sidecars", label: "Media & Sidecars" },
          { id: "automation", label: "Automation" },
          { id: "remotes", label: "Saved Remotes" },
          { id: "signing-keys", label: "Signing Keys" },
          { id: "browsers", label: "Browser Integration" },
          { id: "about", label: "Portable & About" },
        ] as tab (tab.id)}
          <button
            type="button"
            role="tab"
            class="tab"
            class:active={activeTab === tab.id}
            aria-selected={activeTab === tab.id}
            onclick={() => {
              activeTab = tab.id as SettingsTab;
              if (tab.id === "browsers" && onNativeHostStatus) {
                void refreshBrowserStatus();
              }
            }}
          >
            {tab.label}
          </button>
        {/each}
      </div>

      <div class="body" role="tabpanel">
        {#if activeTab === "general"}
          <form class="form" onsubmit={submitGeneral}>
            <div class="field">
              <span>Default download directory</span>
              <div class="inline">
                <input type="text" bind:value={destDir} required />
                <button
                  type="button"
                  class="btn secondary"
                  onclick={async () => {
                    const p = await onPickDirectory();
                    if (p) destDir = p;
                  }}
                >
                  Browse…
                </button>
              </div>
            </div>

            <div class="field">
              <label for="overflow-dir">
                Overflow folder, used when a download does not fit in its normal folder (optional)
              </label>
              <div class="inline">
                <input id="overflow-dir" type="text" bind:value={overflowDir} placeholder="None" />
                <button
                  type="button"
                  class="btn secondary"
                  aria-label="Browse for the overflow folder"
                  onclick={async () => {
                    const p = await onPickDirectory();
                    if (p) overflowDir = p;
                  }}
                >
                  Browse…
                </button>
              </div>
            </div>

            <div class="grid2">
              <label class="field">
                <span>Max concurrent downloads (1–16)</span>
                <input type="number" min="1" max="16" bind:value={maxConcurrent} />
              </label>
              <label class="field">
                <span>Default connections per download (1–16)</span>
                <input type="number" min="1" max="16" bind:value={maxConns} />
              </label>
              <label class="field">
                <span>Write buffer (4–32 MiB)</span>
                <input type="number" min="4" max="32" bind:value={writeBufferMb} />
              </label>
              <label class="field">
                <span>Global speed limit (MB/s, blank = unlimited)</span>
                <input type="number" min="0" step="0.5" bind:value={globalMaxMb} placeholder="Unlimited" />
              </label>
              <label class="field">
                <span>HTTP/3 mode</span>
                <select bind:value={http3Mode}>
                  <option value="auto">Auto (H3 → H2 → H1.1 fallback)</option>
                  <option value="prefer">Prefer HTTP/3</option>
                  <option value="disabled">Disabled</option>
                </select>
              </label>
            </div>

            <label class="check">
              <input type="checkbox" bind:checked={pauseOnMetered} />
              <span>Pause downloads on metered connections, such as a mobile hotspot, and resume them afterwards</span>
            </label>
            <label class="check">
              <input type="checkbox" bind:checked={overwriteExisting} />
              <span>Overwrite existing files instead of auto-renaming</span>
            </label>
            <label class="check">
              <input type="checkbox" bind:checked={sqliteFull} />
              <span>SQLite synchronous = FULL (extra power-loss safety)</span>
            </label>
            <label class="check">
              <input
                type="checkbox"
                checked={silentMode}
                onchange={(e) => onToggleSilentMode((e.currentTarget as HTMLInputElement).checked)}
              />
              <span>Silent toast-only mode (synced with tray)</span>
            </label>

            <div class="actions">
              {#if saveError}<span class="caveat update-error" role="alert">{saveError}</span>{/if}
              {#if savedMsg}<span class="saved">{savedMsg}</span>{/if}
              <button type="submit" class="btn primary" disabled={saving}>
                {saving ? "Saving…" : "Save settings"}
              </button>
            </div>
          </form>
        {:else if activeTab === "network"}
          <NetworkProtocolsTab />
        {:else if activeTab === "signing-keys"}
          <SigningKeysTab />
        {:else if activeTab === "rules"}
          <RulesEditor
            {rules}
            onCreate={onCreateRule}
            onUpdate={onUpdateRule}
            onDelete={onDeleteRule}
            onTest={onTestRule}
            {onPickDirectory}
          />
        {:else if activeTab === "schedule"}
          <ScheduleEditor {schedule} onSave={onSaveSchedule} />
        {:else if activeTab === "browsers"}
          <div class="form">
            <p class="caveat" style="margin-top: 0">
              Native Messaging host registration is strictly opt-in and per-user (HKCU / XDG /
              ~/Library). Nothing is modified until you review the plan and confirm below.
            </p>
            <div class="inline">
              <button
                type="button"
                class="btn secondary"
                disabled={browserBusy || !onNativeHostStatus}
                onclick={() => void refreshBrowserStatus()}
              >
                {browserBusy ? "Checking…" : "Refresh status"}
              </button>
              <button
                type="button"
                class="btn primary"
                disabled={browserBusy || !onNativeHostInstallPlan}
                onclick={async () => {
                  if (!onNativeHostInstallPlan) return;
                  browserBusy = true;
                  browserError = null;
                  try {
                    pendingPlan = await onNativeHostInstallPlan();
                    pendingAction = "install";
                    pendingBrowsers = undefined;
                  } catch (err) {
                    browserError =
                      (err as { message?: string } | null)?.message ??
                      "Could not build install plan.";
                  } finally {
                    browserBusy = false;
                  }
                }}
              >
                Preview install plan (all)
              </button>
            </div>
            {#if browserError}
              <p class="caveat update-error" role="alert">{browserError}</p>
            {/if}
            {#if pendingPlan && pendingAction === "install"}
              <div class="plan-box" role="region" aria-label="Pending browser integration plan">
                <strong>Confirm install ({pendingPlan.mode} mode)</strong>
                <div class="mono">Host target: {pendingPlan.hostTargetPath}</div>
                <ul class="plan-list">
                  {#each pendingPlan.actions as act (act)}
                    <li class="mono">{act}</li>
                  {/each}
                </ul>
                {#if pendingPlan.skippedForeign.length > 0}
                  <div class="caveat">
                    Preserved foreign entries: {pendingPlan.skippedForeign.join(", ")}
                  </div>
                {/if}
                <div class="actions">
                  <button
                    type="button"
                    class="btn secondary"
                    onclick={() => {
                      pendingPlan = null;
                      pendingAction = null;
                    }}
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    class="btn primary"
                    disabled={browserBusy || !onNativeHostInstall}
                    onclick={async () => {
                      if (!onNativeHostInstall) return;
                      browserBusy = true;
                      browserError = null;
                      try {
                        await onNativeHostInstall({
                          ...(pendingBrowsers ? { browsers: pendingBrowsers } : {}),
                          confirmed: true,
                        });
                        pendingPlan = null;
                        pendingAction = null;
                        await refreshBrowserStatus();
                      } catch (err) {
                        browserError =
                          (err as { message?: string } | null)?.message ??
                          "Could not register native host.";
                      } finally {
                        browserBusy = false;
                      }
                    }}
                  >
                    Confirm &amp; install
                  </button>
                </div>
              </div>
            {/if}
            <div class="browser-list">
              {#each browserRows as row (row.browser)}
                <div class="browser-row">
                  <div class="browser-meta">
                    <strong style="text-transform: capitalize">{row.browser}</strong>
                    <span class="badge" data-state={row.state}>{row.state}</span>
                    <span class="muted">{row.detail}</span>
                  </div>
                  <div class="inline">
                    {#if row.state === "stale" && onNativeHostInstallPlan}
                      <button
                        type="button"
                        class="btn secondary"
                        disabled={browserBusy}
                        onclick={async () => {
                          browserBusy = true;
                          browserError = null;
                          try {
                            pendingPlan = await onNativeHostInstallPlan([row.browser]);
                            pendingAction = "install";
                            pendingBrowsers = [row.browser];
                          } catch (err) {
                            browserError =
                              (err as { message?: string } | null)?.message ??
                              "Could not build repair plan.";
                          } finally {
                            browserBusy = false;
                          }
                        }}
                      >
                        Repair
                      </button>
                    {/if}
                    {#if (row.state === "installed" || row.state === "stale") && onNativeHostUninstall}
                      <button
                        type="button"
                        class="btn secondary"
                        disabled={browserBusy}
                        onclick={async () => {
                          browserBusy = true;
                          browserError = null;
                          try {
                            await onNativeHostUninstall({
                              browsers: [row.browser],
                              confirmed: true,
                            });
                            await refreshBrowserStatus();
                          } catch (err) {
                            browserError =
                              (err as { message?: string } | null)?.message ??
                              "Could not remove native host registration.";
                          } finally {
                            browserBusy = false;
                          }
                        }}
                      >
                        Uninstall
                      </button>
                    {/if}
                  </div>
                </div>
              {/each}
            </div>
          </div>
        {:else if activeTab === "sidecars"}
          <SidecarsTab />
        {:else if activeTab === "remotes"}
          <RemotesTab />
        {:else if activeTab === "automation"}
          <AutomationTab
            {mediaPlayerPath}
            {clipboardMonitor}
            onUpdatePrefs={onUpdatePrefs ?? (async () => {})}
          />
        {:else}
          <dl class="kv">
            <dt>Mode</dt>
            <dd>{portable?.portable ? "Portable" : "Standard"}</dd>
            {#if portable?.dataDir}
              <dt>Data directory</dt>
              <dd class="mono">{portable.dataDir}</dd>
            {/if}
            <dt>Platform</dt>
            <dd>{portable?.platform ?? "unknown"}</dd>
            <dt>License</dt>
            <dd>MIT OR Apache-2.0</dd>
          </dl>
          {#if portable?.caveat}
            <p class="caveat">{portable.caveat}</p>
          {/if}
          <p class="caveat">
            Zero telemetry: Downdeck never phones home, never injects into browsers, and never
            probes external servers when idle.
          </p>
          {#if onCheckUpdates}
            <div class="update-box">
              <div class="inline">
                <button
                  type="button"
                  class="btn secondary"
                  disabled={checkingUpdates}
                  onclick={async () => {
                    checkingUpdates = true;
                    updateError = null;
                    updateDownloaded = false;
                    updateStatus = null;
                    try {
                      updateStatus = await onCheckUpdates();
                    } catch (err) {
                      updateError =
                        (err as { message?: string } | null)?.message ??
                        "Could not check for updates.";
                    } finally {
                      checkingUpdates = false;
                    }
                  }}
                >
                  {checkingUpdates ? "Checking…" : "Check for updates"}
                </button>
                {#if updateStatus?.updateAvailable && onDownloadUpdate}
                  <button
                    type="button"
                    class="btn primary"
                    disabled={downloadingUpdate}
                    onclick={async () => {
                      downloadingUpdate = true;
                      updateError = null;
                      try {
                        await onDownloadUpdate();
                        updateDownloaded = true;
                      } catch (err) {
                        updateError =
                          (err as { message?: string } | null)?.message ??
                          "Could not download the update.";
                      } finally {
                        downloadingUpdate = false;
                      }
                    }}
                  >
                    {downloadingUpdate ? "Downloading…" : "Download update"}
                  </button>
                {/if}
                {#if updateStatus?.updateAvailable && updateDownloaded && onOpenUpdate}
                  <button
                    type="button"
                    class="btn secondary"
                    onclick={async () => {
                      updateError = null;
                      try {
                        await onOpenUpdate();
                      } catch (err) {
                        updateError =
                          (err as { message?: string } | null)?.message ??
                          "Could not open the update installer.";
                      }
                    }}
                  >
                    Open installer
                  </button>
                {/if}
              </div>
              {#if updateError}
                <p class="caveat update-error" role="alert">{updateError}</p>
              {/if}
              {#if updateStatus}
                <p class="caveat">{updateStatus.message} (key: {updateStatus.keyStatus})</p>
              {/if}
            </div>
          {/if}
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    z-index: 70;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .modal {
    width: min(860px, 94vw);
    max-height: 88vh;
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--sp-2) var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .head h2 {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  .close-btn {
    width: 24px;
    height: 24px;
    border: 0;
    background: transparent;
    color: var(--text-secondary);
    font-size: 16px;
    cursor: pointer;
  }
  .tabs {
    display: flex;
    gap: 2px;
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
  }
  .tab {
    padding: 6px var(--sp-2);
    border: 0;
    border-bottom: 2px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .tab.active {
    color: var(--text-primary);
    border-bottom-color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .body {
    flex: 1;
    overflow: auto;
    padding: var(--sp-3);
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    font-size: var(--fs-xs);
  }
  .grid2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--sp-2);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    color: var(--text-secondary);
  }
  .field input,
  .field select {
    height: 28px;
    padding: 0 6px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-primary);
    font-size: var(--fs-xs);
  }
  .inline {
    display: flex;
    gap: var(--sp-2);
  }
  .inline input {
    flex: 1;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-2);
    margin-top: var(--sp-2);
  }
  .saved {
    color: var(--status-success);
  }
  .kv {
    margin: 0;
    display: grid;
    grid-template-columns: 120px minmax(0, 1fr);
    gap: 6px var(--sp-2);
    font-size: var(--fs-xs);
  }
  .kv dt {
    color: var(--text-secondary);
  }
  .kv dd {
    margin: 0;
  }
  .caveat {
    margin: var(--sp-3) 0 0;
    padding: var(--sp-2);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    border: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .btn {
    height: 28px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
  }
  .btn.secondary {
    background: var(--bg-subtle);
    border-color: var(--line-strong);
    color: var(--text-primary);
  }
  .mono {
    font-family: var(--font-mono);
  }
  .browser-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .browser-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: 6px var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
  }
  .browser-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .muted {
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-strong);
    font-size: 11px;
    font-weight: var(--fw-semibold);
  }
  .badge[data-state="installed"] {
    border-color: var(--status-success);
    color: var(--status-success);
  }
  .badge[data-state="stale"] {
    border-color: var(--status-warning);
    color: var(--status-warning);
  }
  .badge[data-state="foreign"],
  .badge[data-state="unsupported_sandbox"] {
    border-color: var(--status-danger);
    color: var(--status-danger);
  }
  .plan-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: var(--sp-2);
    border: var(--hairline) solid var(--accent);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
  }
  .plan-list {
    margin: 0;
    padding-left: 18px;
    font-size: 11px;
  }
</style>
