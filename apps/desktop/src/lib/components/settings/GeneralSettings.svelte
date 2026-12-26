<script lang="ts">
  import { untrack } from "svelte";
  import { playCompletionChime } from "../../chime";
  import { api } from "../../ipc";
  import type { Preferences } from "../../preferences.svelte";
  import { anchor } from "../../settingsIndex";
  import { loadSoundPrefs, saveSoundPrefs, type SoundPrefs } from "../../soundPrefs";
  import { Task } from "../../task.svelte";
  import type { DensityPref, SettingsViewDto, ThemePref } from "../../types";
  import BackupSettings from "./BackupSettings.svelte";
  import ChoiceRow from "./ChoiceRow.svelte";
  import DaemonForm, { type SaveSettings } from "./DaemonForm.svelte";
  import FolderField from "./FolderField.svelte";
  import StartWithComputer from "./StartWithComputer.svelte";
  import SwitchRow from "./SwitchRow.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    settings,
    prefs,
    onSave,
  }: { settings: SettingsViewDto; prefs: Preferences; onSave: SaveSettings } = $props();

  const THEMES: { value: ThemePref; label: string }[] = [
    { value: "system", label: "System" },
    { value: "light", label: "Light" },
    { value: "dark", label: "Dark" },
  ];
  const DENSITIES: { value: DensityPref; label: string }[] = [
    { value: "default", label: "Comfortable" },
    { value: "compact", label: "Compact" },
  ];

  const saved = untrack(() => settings);
  let destDir = $state(saved.defaultDestDir);
  let overflowDir = $state(saved.overflowDir ?? "");
  let watchDir = $state(saved.watchDir ?? "");
  let overwriteExisting = $state(saved.overwriteExisting);
  const clipboard = new Task();
  let sound = $state.raw<SoundPrefs>(loadSoundPrefs());

  function setSound(next: SoundPrefs) {
    sound = next;
    saveSoundPrefs(next);
  }
</script>

<section class="panel">
  <h3>Appearance</h3>
  <ChoiceRow
    id={anchor("theme")}
    label="Theme"
    options={THEMES}
    value={prefs.theme}
    onChange={(theme) => prefs.update({ theme })}
  />
  <ChoiceRow
    id={anchor("density")}
    label="Row height"
    options={DENSITIES}
    value={prefs.density}
    onChange={(density) => prefs.update({ density })}
  />
</section>

<section class="panel">
  <h3>Folders</h3>
  <DaemonForm
    {settings}
    edited={{
      defaultDestDir: destDir.trim(),
      overflowDir: overflowDir.trim() || null,
      watchDir: watchDir.trim() || null,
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
    <FolderField
      id={anchor("watch-folder")}
      label="Watch folder (optional)"
      hint="Put a torrent, a Metalink file or a text file with links in it, and Downdeck adds the downloads. The file then goes into “processed” there, or into “failed”."
      placeholder="None"
      bind:value={watchDir}
    />
    <label class="check" id={anchor("overwrite")}>
      <input type="checkbox" bind:checked={overwriteExisting} />
      <span>Overwrite existing files instead of choosing a new name</span>
    </label>
  </DaemonForm>
</section>

<section class="panel">
  <h3>Behaviour</h3>
  <StartWithComputer id={anchor("start-with-computer")} />
  <SwitchRow
    id={anchor("clipboard")}
    label="Watch the clipboard"
    hint="Offers to download a web link that you copy."
    checked={prefs.clipboardMonitor}
    disabled={clipboard.busy}
    onChange={(on) =>
      clipboard.run("The clipboard could not be watched.", async () => {
        prefs.clipboardMonitor = await api.setClipboardMonitor(on);
      })}
  />
  <TaskMessage task={clipboard} />
  <SwitchRow
    id={anchor("ask-where")}
    label="Ask where to save"
    hint="For each download from the browser. It already loads meanwhile."
    checked={prefs.askWhereToSave}
    onChange={(askWhereToSave) => prefs.update({ askWhereToSave })}
  />
  <SwitchRow
    id={anchor("show-progress")}
    label="Show the progress of new downloads"
    hint="In a small window, when a download starts while you use another program."
    checked={prefs.showProgress}
    onChange={(showProgress) => prefs.update({ showProgress })}
  />
  <SwitchRow
    id={anchor("silent")}
    label="Silent mode"
    hint="Only system notifications, never a window. The tray menu has the same switch."
    checked={prefs.silentMode}
    onChange={(silentMode) => prefs.update({ silentMode })}
  />
  <SwitchRow
    id={anchor("sound")}
    label="Sound when a download is complete"
    checked={sound.completionSound}
    onChange={(completionSound) => {
      setSound({ ...sound, completionSound });
      // Turned on, it is heard once, also at night.
      playCompletionChime({ enabled: completionSound, quietHours: false });
    }}
  />
  {#if sound.completionSound}
    <SwitchRow
      label="No sound at night"
      hint="From 22:00 to 07:00."
      checked={sound.quietHours}
      onChange={(quietHours) => setSound({ ...sound, quietHours })}
    />
  {/if}
</section>

<section class="panel" id={anchor("backup")}>
  <h3>Backup</h3>
  <BackupSettings {prefs} {sound} onSound={setSound} />
</section>
