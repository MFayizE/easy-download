<script lang="ts" module>
  import type { SettingsPatchDto, SettingsViewDto } from "../../types";

  /** Saves some settings of the daemon and returns all of them as they are now. */
  export type SaveSettings = (patch: SettingsPatchDto) => Promise<SettingsViewDto>;
</script>

<script lang="ts">
  import type { Snippet } from "svelte";
  import { Task } from "../../task.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    settings,
    edited,
    onSave,
    children,
  }: {
    settings: SettingsViewDto;
    /** What the form says now. */
    edited: SettingsPatchDto;
    onSave: SaveSettings;
    children: Snippet;
  } = $props();

  const task = new Task();
  // Only what the user changed is sent, so an older daemon gets no field that it does not know.
  const patch = $derived(
    Object.fromEntries(
      Object.entries(edited).filter(
        ([key, value]) => value !== (settings[key as keyof SettingsViewDto] ?? null),
      ),
    ) as SettingsPatchDto,
  );
  const unchanged = $derived(Object.keys(patch).length === 0);

  function onsubmit(e: SubmitEvent) {
    e.preventDefault();
    if (unchanged) return;
    void task.run("Could not save the settings.", async () => {
      await onSave(patch);
      return "Settings saved.";
    });
  }
</script>

<form class="stack" {onsubmit}>
  {@render children()}
  <TaskMessage {task} />
  <div class="actions">
    <button type="submit" class="btn primary" disabled={task.busy || unchanged}>
      {task.busy ? "Saving…" : "Save settings"}
    </button>
  </div>
</form>
