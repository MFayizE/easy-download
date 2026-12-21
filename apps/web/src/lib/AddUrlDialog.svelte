<script lang="ts">
  import { parseUrls } from "./parseUrls";
  let {
    onAdd,
    onClose,
  }: { onAdd: (urls: string[], paused: boolean) => Promise<boolean>; onClose: () => void } = $props();

  let text = $state("");
  let paused = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    const urls = parseUrls(text);
    if (urls.length === 0 || busy) return;
    busy = true;
    error = null;
    const ok = await onAdd(urls, paused);
    busy = false;
    if (ok) onClose();
    else error = "Some downloads could not be added. Check the URLs and your key's scope.";
  }
</script>

<div class="overlay" role="presentation" onclick={onClose} onkeydown={(e) => e.key === "Escape" && onClose()}>
  <div class="dialog" role="dialog" aria-modal="true" aria-label="Add downloads" tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={(e) => e.stopPropagation()}>
    <form class="stack" onsubmit={submit}>
    <h2>Add downloads</h2>
    <label for="add-urls">One URL per line (http, https, ftp, sftp, magnet)</label>
    <textarea id="add-urls" rows="5" bind:value={text} spellcheck="false"></textarea>
    <label class="check"><input type="checkbox" bind:checked={paused} /> Add paused</label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy || parseUrls(text).length === 0}>{busy ? "Adding…" : "Add"}</button>
    </div>
    </form>
  </div>
</div>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .overlay {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    display: grid;
    place-items: center;
    z-index: 10;
  }
  .dialog {
    width: min(520px, calc(100vw - 24px));
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-lg);
  }
  textarea {
    width: 100%;
    font-family: var(--font-mono);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    padding: var(--sp-2);
  }
  .check {
    display: flex;
    gap: var(--sp-2);
    align-items: center;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
  .error {
    color: var(--status-danger);
    margin: 0;
  }
</style>
