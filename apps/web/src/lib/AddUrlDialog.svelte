<script lang="ts">
  import Dialog from "./components/Dialog.svelte";
  import { parseUrls } from "./parseUrls";

  let {
    initialText = "",
    onAdd,
    onClose,
  }: {
    initialText?: string;
    /** Adds the links and returns those that were refused. */
    onAdd: (urls: string[], paused: boolean) => Promise<string[]>;
    onClose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let text = $state(initialText);
  let paused = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);

  let { urls, problem } = $derived(parseUrls(text));

  async function submit() {
    if (busy) return;
    if (problem || urls.length === 0) {
      error = problem ?? "Enter a link first.";
      return;
    }
    busy = true;
    error = null;
    const total = urls.length;
    const refused = await onAdd(urls, paused);
    busy = false;
    if (refused.length === 0) {
      onClose();
      return;
    }
    // Only these are left, so that a second attempt adds nothing twice.
    text = refused.join("\n");
    error = `${refused.length} of ${total} could not be added. Check the ${refused.length === 1 ? "link" : "links"} and what your key may do.`;
  }
</script>

<Dialog title="Add download" width={520} {onClose} onSubmit={() => void submit()}>
  <div class="field">
    <label for="add-urls">Links</label>
    <textarea
      id="add-urls"
      rows={Math.min(8, Math.max(3, text.split("\n").length))}
      bind:value={text}
      placeholder="Paste one or more links"
      spellcheck="false"
      autocapitalize="none"
      aria-describedby="add-hint"
      aria-invalid={error !== null}
      data-autofocus
      oninput={() => (error = null)}
    ></textarea>
    <span id="add-hint" class="hint">
      One link in each line. part[01-24].rar stands for 24 links. The files go to this server.
    </span>
  </div>
  {#if error}<p class="message err" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <label class="check"><input type="checkbox" bind:checked={paused} /> Start paused</label>
    <button type="button" class="btn" onclick={onClose}>Cancel</button>
    <button type="submit" class="btn primary" disabled={busy}>
      {busy ? "Adding…" : urls.length > 1 ? `Add ${urls.length} downloads` : "Add download"}
    </button>
  {/snippet}
</Dialog>

<style>
  .check {
    margin-right: auto;
  }
  @media (max-width: 719px) {
    .check {
      flex: 1 0 100%;
    }
  }
</style>
