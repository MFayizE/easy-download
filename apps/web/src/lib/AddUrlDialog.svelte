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

  let urls = $derived(parseUrls(text));

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (urls.length === 0 || busy) return;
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

<Dialog title="Add downloads" width={520} {onClose}>
  <form class="stack" onsubmit={submit}>
    <div class="field">
      <label for="add-urls">One URL per line (http, https; supports [01-24] batch wildcards)</label>
      <textarea id="add-urls" class="mono" rows="6" bind:value={text} spellcheck="false" autocapitalize="none" data-autofocus></textarea>
    </div>
    <label class="check"><input type="checkbox" bind:checked={paused} /> Add paused</label>
    {#if error}<p class="message err" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy || urls.length === 0}>{busy ? "Adding…" : "Add"}</button>
    </div>
  </form>
</Dialog>
