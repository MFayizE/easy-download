<script lang="ts">
  import { SvelteSet } from "svelte/reactivity";
  import { isSensitiveHeader, type HeaderDraft } from "../requestHeaders";
  import Icon from "../brand/Icon.svelte";

  let { headers = $bindable() }: { headers: HeaderDraft[] } = $props();

  let nextKey = $derived(headers.reduce((max, h) => Math.max(max, h.key), 0) + 1);
  const revealed = new SvelteSet<number>();
  let listEl = $state<HTMLElement | null>(null);
  let problem = $state<string | null>(null);

  // A text field would silently join the lines into one value.
  function refuseLines(e: ClipboardEvent) {
    const text = e.clipboardData?.getData("text") ?? "";
    const several = /[\r\n\0]/.test(text.replace(/\r?\n$/, ""));
    problem = several ? "A header name or value must not contain a line break." : null;
    if (several) e.preventDefault();
  }

  function add() {
    headers.push({ key: nextKey, name: "", value: "" });
    queueMicrotask(() => {
      const names = listEl?.querySelectorAll<HTMLInputElement>("input.name");
      names?.[names.length - 1]?.focus();
    });
  }

  function remove(key: number) {
    revealed.delete(key);
    headers = headers.filter((h) => h.key !== key);
  }

  function toggle(key: number) {
    if (!revealed.delete(key)) revealed.add(key);
  }
</script>

<fieldset bind:this={listEl} onpaste={refuseLines}>
  <legend>Request headers (optional)</legend>
  {#each headers as header, i (header.key)}
    {@const label = header.name.trim() || `header ${i + 1}`}
    {@const sensitive = isSensitiveHeader(header.name)}
    <div class="line">
      <input
        class="name"
        type="text"
        bind:value={header.name}
        placeholder="Name"
        aria-label={`Name of header ${i + 1}`}
        autocomplete="off"
        spellcheck="false"
      />
      <input
        class="value"
        type={sensitive && !revealed.has(header.key) ? "password" : "text"}
        bind:value={header.value}
        placeholder="Value"
        aria-label={`Value of ${label}`}
        autocomplete="off"
        spellcheck="false"
      />
      {#if sensitive}
        <button
          type="button"
          class="text-btn"
          aria-pressed={revealed.has(header.key)}
          aria-label={`Show value of ${label}`}
          onclick={() => toggle(header.key)}
        >
          Show
        </button>
      {/if}
      <button
        type="button"
        class="text-btn"
        aria-label={`Remove ${label}`}
        onclick={() => remove(header.key)}
      >
        <Icon name="close" size={16} />
      </button>
    </div>
  {/each}
  {#if problem}
    <p role="alert">{problem}</p>
  {/if}
  <button type="button" class="text-btn" onclick={add}>Add header</button>
</fieldset>

<style>
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-1);
    max-height: 30vh;
    overflow-y: auto;
  }
  legend {
    padding: 0 0 var(--sp-1);
    font-size: var(--fs-sm);
    color: var(--text-secondary);
  }
  p {
    margin: 0;
    font-size: var(--fs-sm);
    color: var(--status-danger);
  }
  .text-btn[aria-pressed="true"] {
    border-color: var(--accent);
  }
  .line {
    display: flex;
    gap: var(--sp-1);
    width: 100%;
  }
  input {
    height: 28px;
    min-width: 0;
    padding: 0 var(--sp-2);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-size: var(--fs-sm);
  }
  .name {
    flex: 2;
  }
  .value {
    flex: 3;
  }
  .text-btn {
    min-width: 28px;
    min-height: 28px;
    padding: 0 var(--sp-2);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
</style>
