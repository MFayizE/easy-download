<script lang="ts">
  import { api } from "../../ipc";
  import type { Preferences } from "../../preferences.svelte";
  import { readBackup, writeBackup } from "../../settingsBackup";
  import type { SoundPrefs } from "../../soundPrefs";
  import { Task } from "../../task.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    prefs,
    sound,
    onSound,
  }: { prefs: Preferences; sound: SoundPrefs; onSound: (next: SoundPrefs) => void } = $props();

  const task = new Task();
  let picker = $state<HTMLInputElement | null>(null);

  const save = () =>
    task.run("The backup could not be written.", async () => {
      const [rules, schedule] = await Promise.all([api.listRules(), api.getSchedule()]);
      const { theme, density } = prefs;
      const text = writeBackup({ rules, schedule, sound, theme, density });
      const link = document.createElement("a");
      link.href = URL.createObjectURL(new Blob([text], { type: "application/json" }));
      link.download = `downdeck-backup-${new Date().toISOString().slice(0, 10)}.json`;
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 1000);
      return `Backup saved, with ${counted(rules.length)} and the weekly schedule.`;
    });

  const restore = (file: File) =>
    task.run("The backup could not be read.", async () => {
      const backup = readBackup(await file.text());
      const known = new Set((await api.listRules()).map((rule) => rule.name));
      const missing = backup.rules.filter((rule) => !known.has(rule.name));
      let refused = 0;
      for (const rule of missing) {
        await api.createRule({ ...rule, id: null }).catch(() => (refused += 1));
      }
      if (backup.schedule) await api.updateSchedule(backup.schedule);
      const { theme, density } = backup;
      prefs.update({ ...(theme && { theme }), ...(density && { density }) });
      onSound(backup.sound);
      const kept = backup.rules.length - missing.length;
      return [
        `Restored, with ${counted(missing.length - refused)}.`,
        kept > 0 && `${counted(kept)} had the name of one that you have, and stayed as they are.`,
        refused > 0 && `${counted(refused)} could not be used on this computer.`,
      ]
        .filter(Boolean)
        .join(" ");
    });

  const counted = (n: number) => (n === 1 ? "1 routing rule" : `${n} routing rules`);
</script>

<p class="hint">
  Routing rules, the weekly schedule and the appearance, in one file. Passwords and keys are never in
  it.
</p>
<div class="inline">
  <button type="button" class="btn" disabled={task.busy} onclick={() => void save()}>
    Save backup…
  </button>
  <button type="button" class="btn" disabled={task.busy} onclick={() => picker?.click()}>
    Restore…
  </button>
  <input
    bind:this={picker}
    type="file"
    accept="application/json,.json"
    aria-label="Backup file"
    hidden
    onchange={(e) => {
      const file = e.currentTarget.files?.[0];
      e.currentTarget.value = "";
      if (file) void restore(file);
    }}
  />
</div>
<TaskMessage {task} />
