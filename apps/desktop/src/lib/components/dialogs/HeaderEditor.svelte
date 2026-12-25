<script lang="ts">
  import { isSensitiveHeader, type HeaderDraft } from "../../requestHeaders";
  import Icon from "../../brand/Icon.svelte";

  let { headers = $bindable() }: { headers: HeaderDraft[] } = $props();

  let nextKey = $derived(headers.reduce((max, h) => Math.max(max, h.key), 0) + 1);
  /** The headers whose secret value is shown. */
  let revealed = $state.raw<readonly number[]>([]);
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
    headers = headers.filter((h) => h.key !== key);
  }

  function toggle(key: number) {
    revealed = revealed.includes(key) ? revealed.filter((k) => k !== key) : [...revealed, key];
  }
</script>

<fieldset bind:this={listEl} onpaste={refuseLines}>
  <legend>Request headers <span>(optional)</span></legend>
  {#each headers as header, i (header.key)}
    {@const label = header.name.trim() || `header ${i + 1}`}
    {@const sensitive = isSensitiveHeader(header.name)}
    <div class="line">
      <input
        class="input name"
        type="text"
        bind:value={header.name}
        placeholder="Name"
        aria-label={`Name of header ${i + 1}`}
        autocomplete="off"
        spellcheck="false"
      />
      <input
        class="input value"
        type={sensitive && !revealed.includes(header.key) ? "password" : "text"}
        bind:value={header.value}
        placeholder="Value"
        aria-label={`Value of ${label}`}
        autocomplete="off"
        spellcheck="false"
      />
      {#if sensitive}
        <button
          type="button"
          class="btn"
          aria-pressed={revealed.includes(header.key)}
          aria-label={`Show value of ${label}`}
          onclick={() => toggle(header.key)}
        >
          Show
        </button>
      {/if}
      <button
        type="button"
        class="btn icon-only"
        aria-label={`Remove ${label}`}
        onclick={() => remove(header.key)}
      >
        <Icon name="close" size={16} />
      </button>
    </div>
  {/each}
  {#if problem}
    <p class="error" role="alert">{problem}</p>
  {/if}
  <button type="button" class="btn small" onclick={add}>
    <Icon name="plus" size={16} />
    <span>Add header</span>
  </button>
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
    padding: 0 0 6px;
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  legend span {
    color: var(--text-muted);
    font-weight: var(--fw-regular);
  }
  .line {
    display: flex;
    gap: var(--sp-1);
    width: 100%;
  }
  .name {
    flex: 2;
  }
  .value {
    flex: 3;
  }
</style>
