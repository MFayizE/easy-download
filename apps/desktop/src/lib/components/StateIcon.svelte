<script lang="ts">
  import Icon from "../brand/Icon.svelte";

  /** Whether something works, in front of its name. The words beside it say the same. */
  let { tone }: { tone: "ok" | "warn" | "err" | "" } = $props();

  const ICONS = { ok: "check-circle", warn: "clock", err: "alert" } as const;
</script>

{#key tone}
  <span class={`state ${tone}`} aria-hidden="true">
    {#if tone}<Icon name={ICONS[tone]} size={20} />{/if}
  </span>
{/key}

<style>
  .state {
    display: grid;
    flex: none;
    width: 20px;
    height: 20px;
    place-items: center;
    color: var(--text-muted);
  }
  .state:not(.ok, .warn, .err)::before {
    width: 14px;
    height: 14px;
    border: 1.5px solid var(--line-control);
    border-radius: 50%;
    content: "";
  }
  .ok {
    color: var(--status-success);
    animation: arrive 200ms ease-out;
  }
  .warn {
    color: var(--status-warning);
  }
  .err {
    color: var(--status-danger);
  }
  @keyframes arrive {
    from {
      transform: scale(0.6);
    }
  }
</style>
