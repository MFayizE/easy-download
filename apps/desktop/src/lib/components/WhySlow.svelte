<script lang="ts">
  import { ACTIONS, describeEvidence, explainCause } from "../slowness";
  import type { DownloadDiagnostics, SlowAction } from "../types";

  let {
    id,
    load,
    onAction,
  }: {
    id: string;
    load: (id: string) => Promise<DownloadDiagnostics>;
    /** Without it there is no button: the Web interface cannot change what the button would open. */
    onAction?: (action: SlowAction) => void;
  } = $props();

  const POLL_MS = 2000;
  let found = $state<DownloadDiagnostics | null>(null);
  let failed = $state(false);

  $effect(() => {
    const current = id;
    const fetchFor = load;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = async () => {
      // Nobody reads it in a hidden window or browser tab.
      if (!document.hidden) {
        try {
          const next = await fetchFor(current);
          if (stopped) return;
          found = next;
          failed = false;
        } catch {
          if (stopped) return;
          failed = true;
        }
      }
      timer = setTimeout(() => void tick(), POLL_MS);
    };
    void tick();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  });

  let shown = $derived(found?.id === id ? found : null);
  let evidence = $derived(shown ? describeEvidence(shown) : []);
  let action = $derived(shown?.action ? ACTIONS[shown.action] : null);
</script>

<section aria-labelledby="why-slow-title">
  <h3 id="why-slow-title">Why is this slow?</h3>
  <!-- Announced when the cause changes; the numbers below change too often for that. -->
  <p role="status">
    {#if failed}
      The explanation is not available right now.
    {:else if shown}
      {explainCause(shown)}
    {:else}
      Measuring…
    {/if}
  </p>
  {#if !failed && evidence.length > 0}
    <p class="evidence">Measured: {evidence.join(" · ")}</p>
  {/if}
  {#if !failed && action && shown?.action}
    {#if "advice" in action}
      <p>{action.advice}</p>
    {:else if onAction}
      <button type="button" class="btn small" onclick={() => shown?.action && onAction(shown.action)}>
        {action.button}
      </button>
    {/if}
  {/if}
</section>

<style>
  section {
    margin-bottom: var(--sp-2);
    padding: var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
  }
  h3 {
    margin: 0 0 2px;
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
  }
  p {
    margin: 0;
  }
  .evidence {
    color: var(--text-secondary);
  }
  .btn {
    margin-top: var(--sp-1);
  }
</style>
