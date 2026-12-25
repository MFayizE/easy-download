<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { Deck } from "../../deck.svelte";
  import { keysHere } from "../../shortcuts";
  import { isAddable } from "../../smartAdd";

  let {
    deck,
    copiedLinks,
    searchInput = $bindable(null),
    onAdd,
    onOpenPalette,
  }: {
    deck: Deck;
    /** Links that were copied lately, the newest first. */
    copiedLinks: readonly string[];
    searchInput?: HTMLInputElement | null;
    /** Opens the dialog, with these links in it. */
    onAdd: (links?: string) => void;
    onOpenPalette: () => void;
  } = $props();

  /** The field has the focus, or something in the list below it has. */
  let inside = $state(false);
  let box = $state<HTMLElement | null>(null);
  /** A link in the field is something to add. It is never searched for. */
  let link = $state("");

  const offersCopied = $derived(inside && !link && !deck.query && copiedLinks.length > 0);

  function add(links: string) {
    link = "";
    inside = false;
    if (deck.query) deck.setQuery("");
    onAdd(links);
  }

  function oninput(e: Event & { currentTarget: HTMLInputElement }) {
    const text = e.currentTarget.value;
    link = isAddable(text) ? text : "";
    deck.setQuery(link ? "" : text);
  }

  function onpaste(e: ClipboardEvent) {
    const text = e.clipboardData?.getData("text").trim() ?? "";
    // Several lines would lose their line breaks in this field.
    if (!isAddable(text)) return;
    e.preventDefault();
    add(text);
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === "Enter" && link) {
      e.preventDefault();
      add(link.trim());
    } else if (e.key === "Escape" && (link || deck.query)) {
      e.stopPropagation();
      link = "";
      deck.setQuery("");
    } else if (e.key === "ArrowDown") {
      const first = box?.querySelector<HTMLElement>(".copied button");
      if (first) {
        e.preventDefault();
        first.focus();
      }
    }
  }

  function onCopiedKey(e: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (e.key === "Escape") searchInput?.focus();
    if (!step) return;
    e.preventDefault();
    const buttons = [...(box?.querySelectorAll<HTMLElement>(".copied button") ?? [])];
    const next = buttons.indexOf(document.activeElement as HTMLElement) + step;
    (next < 0 ? searchInput : buttons[next])?.focus();
  }
</script>

<header class="topbar">
  <div
    class="omnibox"
    bind:this={box}
    onfocusin={() => (inside = true)}
    onfocusout={(e) => (inside = !!box?.contains(e.relatedTarget as Node | null))}
  >
    <Icon name={link ? "link" : "search"} size={16} />
    <input
      bind:this={searchInput}
      type="search"
      class="input"
      value={link || deck.query}
      placeholder="Search, or paste a link to download"
      title={keysHere("Ctrl+F")}
      aria-label="Search downloads, or paste a link"
      autocomplete="off"
      spellcheck="false"
      {oninput}
      {onpaste}
      {onkeydown}
    />
    {#if link}<span class="enter" role="status">Enter to add</span>{/if}
    {#if offersCopied}
      <div class="copied" role="group" aria-label="Copied links">
        <div class="hint">Copied links</div>
        {#each copiedLinks as url (url)}
          <!-- Without this, the press would take the focus away and close the list before the click. -->
          <button
            type="button"
            class="ellipsis"
            title={url}
            onmousedown={(e) => e.preventDefault()}
            onclick={() => add(url)}
            onkeydown={onCopiedKey}
          >
            {url}
          </button>
        {/each}
      </div>
    {/if}
  </div>

  <button type="button" class="btn ghost" aria-label="Command palette" onclick={onOpenPalette}>
    <kbd>{keysHere("Ctrl+K")}</kbd>
  </button>
  <button type="button" class="btn primary" title={keysHere("Ctrl+N")} onclick={() => onAdd()}>
    <Icon name="plus" size={16} />
    <span>Add</span>
  </button>
</header>

<style>
  .topbar {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-2);
    height: var(--topbar-h);
    padding: 0 var(--sp-3) 0 0;
    background: var(--bg-app);
  }
  .omnibox {
    position: relative;
    flex: 1;
    max-width: 640px;
    margin-right: auto;
  }
  .omnibox > :global(.icon) {
    position: absolute;
    top: 9px;
    left: 11px;
    color: var(--text-muted);
    pointer-events: none;
  }
  .omnibox .input {
    width: 100%;
    height: 34px;
    padding-left: 36px;
  }
  .enter {
    position: absolute;
    top: 8px;
    right: 30px;
    padding: 0 6px;
    border-radius: var(--radius-sm);
    background: var(--accent-subtle);
    color: var(--accent-hover);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    line-height: 18px;
    pointer-events: none;
  }
  .copied {
    position: absolute;
    inset: calc(100% + 4px) 0 auto;
    z-index: 30;
    display: flex;
    flex-direction: column;
    padding: 6px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
  }
  .copied .hint {
    padding: 2px 8px 4px;
  }
  .copied button {
    flex: none;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .copied button:is(:hover, :focus-visible) {
    background: var(--bg-hover);
  }
  .copied button:focus-visible {
    outline-offset: -2px;
  }
</style>
