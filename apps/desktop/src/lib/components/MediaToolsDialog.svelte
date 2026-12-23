<script lang="ts">
  /** First use of the external media tools. Nothing is requested unless `onAccept` runs. */
  let {
    open,
    onAccept,
    onDecline,
  }: { open: boolean; onAccept: () => void; onDecline: () => void } = $props();

  const TOOLS = [
    {
      name: "yt-dlp",
      publisher: "yt-dlp project",
      license: "Unlicense",
      size: "about 25–40 MB",
    },
    {
      name: "Deno",
      publisher: "Deno Land Inc.",
      license: "MIT",
      size: "about 40–45 MB (about 100 MB on disk)",
    },
  ];

  let declineButton = $state<HTMLButtonElement | null>(null);

  $effect(() => {
    if (open) queueMicrotask(() => declineButton?.focus());
  });

  function onKeydown(e: KeyboardEvent) {
    if (!open || e.key !== "Escape") return;
    // Escape closes this dialog, not the settings behind it.
    e.preventDefault();
    e.stopImmediatePropagation();
    onDecline();
  }
</script>

<svelte:window onkeydowncapture={onKeydown} />

{#if open}
  <div class="scrim" role="presentation">
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="media-tools-title"
      aria-describedby="media-tools-text"
    >
      <h2 id="media-tools-title">Download two external tools?</h2>
      <p id="media-tools-text">
        Saving from video sites needs both programs below. They are made by others, are not part of
        EASY DOWNLOAD, and are downloaded from their official GitHub releases. Each file is checked
        against its published checksum before it is used.
      </p>
      <table>
        <thead>
          <tr><th>Tool</th><th>Publisher</th><th>License</th><th>Download</th></tr>
        </thead>
        <tbody>
          {#each TOOLS as tool (tool.name)}
            <tr>
              <td><strong>{tool.name}</strong></td>
              <td>{tool.publisher}</td>
              <td>{tool.license}</td>
              <td>{tool.size}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p>
        Nothing is downloaded until you accept. If you decline, HLS and DASH streams and all other
        downloads keep working.
      </p>
      <div class="actions">
        <button type="button" class="btn" bind:this={declineButton} onclick={onDecline}>
          Not now
        </button>
        <button type="button" class="btn primary" onclick={onAccept}>Accept and download</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 60;
  }
  .dialog {
    width: min(540px, 92vw);
    background: var(--bg-surface);
    color: var(--text-primary);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    padding: var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    font-size: var(--fs-sm);
  }
  h2,
  p {
    margin: 0;
  }
  h2 {
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  p {
    color: var(--text-secondary);
  }
  table {
    border-collapse: collapse;
    text-align: left;
  }
  th,
  td {
    padding: var(--sp-1) var(--sp-2) var(--sp-1) 0;
    border-bottom: var(--hairline) solid var(--border-subtle);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
  .btn {
    height: 28px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-strong);
    background: var(--bg-subtle);
    color: var(--text-primary);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
    border-color: transparent;
  }
</style>
