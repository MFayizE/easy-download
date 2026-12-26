<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { StartupView } from "../../types";
  import SwitchRow from "./SwitchRow.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  /** The system knows whether it is on, so nothing is stored here. */
  let {
    id,
    tick = false,
  }: {
    id?: string;
    /** A plain box for a small place, and nothing at all in the portable version. */
    tick?: boolean;
  } = $props();

  let entry = $state.raw<StartupView>({ available: true, on: false });
  const task = new Task();
  const show = (answer: () => Promise<StartupView>) =>
    task.run("The setting could not be changed.", async () => {
      entry = await answer();
    });

  const change = (on: boolean) => show(() => api.setStartWithComputer(on));

  onMount(() => void show(api.getStartWithComputer));
</script>

{#if !tick}
  <SwitchRow
    {...id ? { id } : {}}
    label="Start with the computer"
    hint={entry.available
      ? "Without a window, in the tray. Downloads that are not complete go on by themselves."
      : "Not in the portable version, which leaves nothing on this computer."}
    checked={entry.on}
    disabled={task.busy || !entry.available}
    onChange={change}
  />
{:else if entry.available}
  <label class="check">
    <input
      type="checkbox"
      checked={entry.on}
      disabled={task.busy}
      onchange={async (e) => {
        const box = e.currentTarget;
        await change(box.checked);
        box.checked = entry.on;
      }}
    />
    <span>Start with the computer</span>
  </label>
{/if}
<TaskMessage {task} />
