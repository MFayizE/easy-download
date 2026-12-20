<script lang="ts">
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

  function onKeydown(e: KeyboardEvent) {
    if (e.key === "Escape" && payload) {
      e.preventDefault();
      onCancel();
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

{#if payload}
  <div class="backdrop" role="presentation">
    <div
      class="dialog"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="power-cd-title"
      aria-describedby="power-cd-desc"
    >
      <h2 id="power-cd-title">
        Queue finished — {payload.action === "shutdown" ? "Shutting down" : "Sleeping"}
      </h2>
      <p id="power-cd-desc">
        All downloads have completed. This computer will
        <strong>{payload.action === "shutdown" ? "shut down" : "sleep"}</strong>
        in <span class="mono">{remaining}s</span>.
      </p>
      <div class="actions">
        <button type="button" class="btn primary" onclick={onCancel}>
          Cancel {payload.action}
        </button>
        <button type="button" class="btn danger" onclick={() => onExecute(payload.action)}>
          Run now
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay, rgba(0, 0, 0, 0.55));
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 90;
  }
  .dialog {
    width: min(420px, calc(100vw - 32px));
    background: var(--bg-surface);
    color: var(--text-primary);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }
  p {
    margin: 0;
    font-size: 13px;
    color: var(--text-secondary);
    line-height: 1.45;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .btn {
    padding: 6px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-app);
    color: var(--text-primary);
    font-size: 12px;
    cursor: pointer;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
    border-color: var(--accent);
  }
  .btn.danger {
    background: var(--status-danger);
    color: var(--on-danger);
    border-color: var(--status-danger);
  }
  .mono {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
  }
</style>
