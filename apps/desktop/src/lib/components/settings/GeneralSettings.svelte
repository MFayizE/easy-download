<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../../ipc";
  import type { Preferences } from "../../preferences.svelte";
  import { encodeQrMatrix } from "../../qrSvg";
  import { anchor } from "../../settingsIndex";
  import {
    buildSettingsBackupJson,
    importSettingsBackupJson,
    loadUxPrefs,
    saveUxPrefs,
  } from "../../settingsBackup";
  import { Task } from "../../task.svelte";
  import type { DensityPref, SettingsViewDto, ThemePref } from "../../types";
  import DaemonForm, { type SaveSettings } from "./DaemonForm.svelte";
  import FolderField from "./FolderField.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    settings,
    prefs,
    onSave,
  }: { settings: SettingsViewDto; prefs: Preferences; onSave: SaveSettings } = $props();

  const saved = untrack(() => settings);
  let destDir = $state(saved.defaultDestDir);
  let overflowDir = $state(saved.overflowDir ?? "");
  let overwriteExisting = $state(saved.overwriteExisting);
  const clipboard = new Task();
  let uxPrefs = $state(loadUxPrefs());
  let backupStatus = $state<{ text: string; tone: "ok" | "err" } | null>(null);
  let backupInput = $state<HTMLInputElement | null>(null);
  let mobileUrl = $state("http://localhost:7890/");
  const qr = $derived(encodeQrMatrix(mobileUrl));

  function updateUx(patch: Partial<typeof uxPrefs>) {
    uxPrefs = { ...uxPrefs, ...patch };
    saveUxPrefs(uxPrefs);
  }

  async function exportBackup() {
    const [rules, schedule] = await Promise.all([
      api.listRules().catch(() => []),
      api.getSchedule().catch(() => null),
    ]);
    const json = buildSettingsBackupJson({ rules, schedule });
    const blob = new Blob([json], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `downdeck-backup-${new Date().toISOString().slice(0, 10)}.json`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    backupStatus = {
      text: `Exported ${rules.length} rule(s), schedule, named queues, and preferences (no secrets).`,
      tone: "ok",
    };
  }

  async function onImportFile(e: Event) {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    if (!file) return;
    const res = importSettingsBackupJson(await file.text());
    if (!res.ok) {
      backupStatus = { text: res.error, tone: "err" };
    } else {
      let restoredRules = 0;
      for (const rule of res.rules) {
        try {
          await api.createRule(rule);
          restoredRules++;
        } catch {
          // Skip duplicate or invalid rules cleanly.
        }
      }
      if (res.schedule) {
        await api.updateSchedule(res.schedule).catch(() => {});
      }
      backupStatus = {
        text: `Imported ${res.queueCount} queue(s), ${restoredRules} rule(s), and preferences.`,
        tone: "ok",
      };
    }
    (e.currentTarget as HTMLInputElement).value = "";
  }
</script>

<section class="panel">
  <h3>Appearance</h3>
  <div class="grid2">
    <label class="field" id={anchor("theme")}>
      <span>Theme</span>
      <select
        value={prefs.theme}
        onchange={(e) => prefs.update({ theme: e.currentTarget.value as ThemePref })}
      >
        <option value="system">Same as the system</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>
    <label class="field" id={anchor("density")}>
      <span>Row height</span>
      <select
        value={prefs.density}
        onchange={(e) => prefs.update({ density: e.currentTarget.value as DensityPref })}
      >
        <option value="default">Comfortable</option>
        <option value="compact">Compact</option>
      </select>
    </label>
  </div>
</section>

<section class="panel">
  <h3>Folders</h3>
  <DaemonForm
    {settings}
    edited={{
      defaultDestDir: destDir.trim(),
      overflowDir: overflowDir.trim() || null,
      overwriteExisting,
    }}
    {onSave}
  >
    <FolderField
      id={anchor("folder")}
      label="Default folder"
      hint="New downloads go here, unless a routing rule says otherwise."
      bind:value={destDir}
      required
    />
    <FolderField
      id={anchor("overflow")}
      label="Overflow folder (optional)"
      hint="Used when a download does not fit in its normal folder."
      placeholder="None"
      bind:value={overflowDir}
    />
    <label class="check" id={anchor("overwrite")}>
      <input type="checkbox" bind:checked={overwriteExisting} />
      <span>Overwrite existing files instead of choosing a new name</span>
    </label>
  </DaemonForm>
</section>

<section class="panel">
  <h3>Behaviour</h3>
  <label class="check" id={anchor("clipboard")}>
    <input
      type="checkbox"
      checked={prefs.clipboardMonitor}
      disabled={clipboard.busy}
      onchange={(e) => {
        const box = e.currentTarget;
        void clipboard.run("The clipboard could not be watched.", async () => {
          try {
            prefs.clipboardMonitor = await api.setClipboardMonitor(box.checked);
          } finally {
            box.checked = prefs.clipboardMonitor;
          }
        });
      }}
    />
    <span>Watch the clipboard for web links and offer to add them</span>
  </label>
  <TaskMessage task={clipboard} />
  <label class="check" id={anchor("ask-where")}>
    <input
      type="checkbox"
      checked={prefs.askWhereToSave}
      onchange={(e) => prefs.update({ askWhereToSave: e.currentTarget.checked })}
    />
    <span>Ask where to save each download from the browser. It already loads meanwhile.</span>
  </label>
  <label class="check" id={anchor("silent")}>
    <input
      type="checkbox"
      checked={prefs.silentMode}
      onchange={(e) => prefs.update({ silentMode: e.currentTarget.checked })}
    />
    <span>Silent mode: show system notifications only and never open a window. The tray menu has the same switch.</span>
  </label>
  <label class="check">
    <input
      type="checkbox"
      checked={uxPrefs.autoSortByCategory}
      onchange={(e) => updateUx({ autoSortByCategory: e.currentTarget.checked })}
    />
    <span>Organize downloads automatically into category subfolders (Videos, Archives, Software, Documents)</span>
  </label>
  <label class="check">
    <input
      type="checkbox"
      checked={uxPrefs.completionSound}
      onchange={(e) => updateUx({ completionSound: e.currentTarget.checked })}
    />
    <span>Play a subtle chime when downloads finish</span>
  </label>
  <label class="check">
    <input
      type="checkbox"
      checked={uxPrefs.quietHours}
      onchange={(e) => updateUx({ quietHours: e.currentTarget.checked })}
    />
    <span>Quiet hours: mute completion chimes overnight (22:00–07:00)</span>
  </label>
</section>

<section class="panel" id="mobile-companion">
  <h3>Mobile companion (PWA Share Sheet)</h3>
  <p class="hint">
    Scan this offline QR code on your phone to open the Downdeck Web UI and choose “Add to Home Screen”.
    You can then share any YouTube link or file directly to Downdeck from your phone's Share sheet.
  </p>
  <div class="qr-row">
    <label class="field qr-field">
      <span>Local Web UI address</span>
      <input
        type="url"
        bind:value={mobileUrl}
        placeholder="http://192.168.1.42:7890/"
        spellcheck="false"
      />
    </label>
    {#if qr}
      <svg
        class="qr-svg"
        width="104"
        height="104"
        viewBox={`0 0 ${qr.size + 4} ${qr.size + 4}`}
        role="img"
        aria-label={`QR code for ${mobileUrl}`}
      >
        <rect width={qr.size + 4} height={qr.size + 4} fill="#ffffff" />
        {#each qr.modules as row, r (r)}
          {#each row as dark, c (c)}
            {#if dark}
              <rect x={c + 2} y={r + 2} width="1" height="1" fill="#0B1220" />
            {/if}
          {/each}
        {/each}
      </svg>
    {/if}
  </div>
</section>

<section class="panel" id="settings-backup">
  <h3>Backup & portability</h3>
  <p class="hint">Export or restore your routing rules, schedule, named queues, and UI preferences as JSON. Vault passwords and API keys are never exported.</p>
  <div class="inline">
    <button type="button" class="btn small" onclick={() => void exportBackup()}>Export backup (.json)</button>
    <button type="button" class="btn small" onclick={() => backupInput?.click()}>Import backup…</button>
    <input
      bind:this={backupInput}
      type="file"
      accept="application/json,.json"
      hidden
      onchange={(e) => void onImportFile(e)}
    />
  </div>
  {#if backupStatus}
    <p class={`message ${backupStatus.tone}`} role="status">{backupStatus.text}</p>
  {/if}
</section>

<style>
  .qr-row {
    display: flex;
    align-items: center;
    gap: var(--sp-4);
    flex-wrap: wrap;
  }
  .qr-field {
    flex: 1;
    min-width: 200px;
  }
  .qr-svg {
    flex-shrink: 0;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    background: #ffffff;
  }
</style>
