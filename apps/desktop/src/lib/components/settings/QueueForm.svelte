<script lang="ts">
  import { formatHour } from "../../format";
  import type { QueueDto } from "../../types";

  let {
    queue,
    isNew,
    busy,
    onSave,
    onCancel,
  }: {
    queue: QueueDto;
    isNew: boolean;
    busy: boolean;
    onSave: (queue: QueueDto) => void;
    onCancel: () => void;
  } = $props();

  const BYTES_PER_MB = 1_000_000;
  const HOURS = Array.from({ length: 24 }, (_, hour) => hour);

  // svelte-ignore state_referenced_locally (the form opens for one queue)
  const saved = queue;
  let name = $state(saved.name);
  let maxConcurrent = $state(saved.maxConcurrent);
  let limitMb = $state<number | null>(saved.maxBps ? saved.maxBps / BYTES_PER_MB : null);
  let hasHours = $state(saved.startHour !== null);
  let startHour = $state(saved.startHour ?? 23);
  let endHour = $state(saved.endHour ?? 7);

  const save = () =>
    onSave({
      ...saved,
      name: name.trim(),
      maxConcurrent,
      maxBps: limitMb && limitMb > 0 ? Math.round(limitMb * BYTES_PER_MB) : null,
      startHour: hasHours ? startHour : null,
      endHour: hasHours ? endHour : null,
    });
</script>

{#snippet hours()}
  {#each HOURS as hour (hour)}<option value={hour}>{formatHour(hour)}</option>{/each}
{/snippet}

<form
  class="stack"
  aria-label={isNew ? "New queue" : "Edit queue"}
  onsubmit={(e) => {
    e.preventDefault();
    save();
  }}
>
  <div class="grid2">
    <label class="field">
      <span>Name of the queue</span>
      <!-- svelte-ignore a11y_autofocus (the form opens because the user asked for it) -->
      <input type="text" autofocus required maxlength="64" bind:value={name} placeholder="Night" />
    </label>
    <label class="field">
      <span>Downloads at the same time</span>
      <input type="number" min="1" max="16" step="1" required bind:value={maxConcurrent} />
    </label>
    <label class="field">
      <span>Speed limit in MB/s</span>
      <input type="number" min="0" step="any" bind:value={limitMb} placeholder="No limit" />
    </label>
  </div>
  <label class="check">
    <input type="checkbox" bind:checked={hasHours} />
    <span>Only at certain hours</span>
  </label>
  {#if hasHours}
    <div class="grid2">
      <label class="field">
        <span>From</span>
        <select bind:value={startHour}>{@render hours()}</select>
      </label>
      <label class="field">
        <span>Until</span>
        <select bind:value={endHour}>{@render hours()}</select>
      </label>
    </div>
    <p class="hint">What still loads at the end of these hours waits and goes on the next time.</p>
  {/if}
  <div class="actions">
    <button type="button" class="btn" onclick={onCancel}>Cancel</button>
    <button type="submit" class="btn primary" disabled={busy}>
      {isNew ? "Add queue" : "Save queue"}
    </button>
  </div>
</form>
