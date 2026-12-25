<script lang="ts">
  import Dialog from "../Dialog.svelte";
  import type { PowerCountdownPayload } from "../../types";

  let {
    payload,
    onCancel,
    onExecute,
  }: {
    payload: PowerCountdownPayload | null;
    onCancel: () => void;
    onExecute: (action: "sleep" | "shutdown") => void;
  } = $props();

  let remaining = $state(60);

  $effect(() => {
    if (!payload) return;
    remaining = Math.max(1, payload.countdownSecs);
    const timer = setInterval(() => {
      remaining -= 1;
      if (remaining <= 0) {
        clearInterval(timer);
        onExecute(payload.action);
      }
    }, 1000);
    return () => clearInterval(timer);
  });
</script>

{#if payload}
  <Dialog
    role="alertdialog"
    title={payload.action === "shutdown" ? "Shutting down soon" : "Going to sleep soon"}
    width={420}
    describedBy="power-cd-desc"
    closeOnScrim={false}
    onClose={onCancel}
  >
    <p class="text" id="power-cd-desc">
      All downloads are done. This computer will
      {payload.action === "shutdown" ? "shut down" : "sleep"} in
      <strong class="num">{remaining} {remaining === 1 ? "second" : "seconds"}</strong>.
    </p>
    {#snippet footer()}
      <button type="button" class="btn" onclick={() => onExecute(payload.action)}>
        {payload.action === "shutdown" ? "Shut down now" : "Sleep now"}
      </button>
      <button type="button" class="btn primary" data-autofocus onclick={onCancel}>Cancel</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .text {
    margin: 0;
  }
</style>
