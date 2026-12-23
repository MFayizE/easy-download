<script lang="ts">
  import Dialog from "./Dialog.svelte";
  import type { PowerCountdownPayload } from "../types";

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
    title={`Queue finished — ${payload.action === "shutdown" ? "Shutting down" : "Sleeping"}`}
    width={420}
    describedBy="power-cd-desc"
    closeOnScrim={false}
    onClose={onCancel}
  >
    <p class="text" id="power-cd-desc">
      All downloads have completed. This computer will
      <strong>{payload.action === "shutdown" ? "shut down" : "sleep"}</strong>
      in <span class="mono">{remaining}s</span>.
    </p>
    <div class="actions">
      <button type="button" class="btn primary" data-autofocus onclick={onCancel}>
        Cancel {payload.action}
      </button>
      <button type="button" class="btn danger" onclick={() => onExecute(payload.action)}>
        Run now
      </button>
    </div>
  </Dialog>
{/if}

<style>
  .text {
    margin: 0;
  }
</style>
