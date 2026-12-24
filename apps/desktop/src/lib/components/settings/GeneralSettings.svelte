<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../../ipc";
  import type { Preferences } from "../../preferences.svelte";
  import { anchor } from "../../settingsIndex";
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
</section>
