<script lang="ts">
  import type { Snippet } from "svelte";
  import type { Task } from "../../task.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  /** A form that is saved with a button, which is only there while something is not saved. */
  let {
    task,
    changed,
    save,
    onSave,
    children,
  }: {
    task: Task;
    changed: boolean;
    /** What the button says. */
    save: string;
    onSave: () => void;
    children: Snippet;
  } = $props();
</script>

<form
  class="stack"
  onsubmit={(e) => {
    e.preventDefault();
    if (changed && !task.busy) onSave();
  }}
>
  {@render children()}
  <TaskMessage {task} />
  {#if changed}
    <div class="actions">
      <span class="hint">Not saved yet</span>
      <button type="submit" class="btn primary" disabled={task.busy}>
        {task.busy ? "Saving…" : save}
      </button>
    </div>
  {/if}
</form>
