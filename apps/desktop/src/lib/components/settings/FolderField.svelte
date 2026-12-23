<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";

  let {
    id,
    label,
    hint,
    placeholder,
    value = $bindable(),
    required = false,
  }: {
    id: string;
    label: string;
    hint?: string;
    placeholder?: string;
    value: string;
    required?: boolean;
  } = $props();

  const task = new Task();
</script>

<div class="field">
  <label for={id}>{label}</label>
  <div class="inline">
    <input {id} type="text" bind:value {placeholder} {required} />
    <button
      type="button"
      class="btn"
      aria-label={`Browse: ${label}`}
      disabled={task.busy}
      onclick={() =>
        void task.run("No folder was chosen.", async () => {
          value = (await api.pickDirectory()).path ?? value;
        })}
    >
      Browse…
    </button>
  </div>
  {#if hint}<p class="hint">{hint}</p>{/if}
  {#if task.error}<p class="message err" role="alert">{task.error}</p>{/if}
</div>
