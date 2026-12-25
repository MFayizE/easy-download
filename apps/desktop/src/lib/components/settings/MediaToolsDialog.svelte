<script lang="ts">
  import Dialog from "../Dialog.svelte";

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
</script>

{#if open}
  <Dialog
    title="Download two external tools?"
    width={540}
    describedBy="media-tools-text"
    closeOnScrim={false}
    onClose={onDecline}
  >
    <p class="hint" id="media-tools-text">
      Saving from video sites needs both programs below. They are made by others, are not part of
      Downdeck, and are downloaded from their official GitHub releases. Each file is checked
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
    <p class="hint">
      Nothing is downloaded until you accept. If you decline, HLS and DASH streams and all other
      downloads keep working.
    </p>
    {#snippet footer()}
      <button type="button" class="btn" data-autofocus onclick={onDecline}>Not now</button>
      <button type="button" class="btn primary" onclick={onAccept}>Accept and download</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  table {
    border-collapse: collapse;
    text-align: left;
  }
  th {
    color: var(--text-muted);
    font-weight: var(--fw-semibold);
  }
  th,
  td {
    padding: 6px var(--sp-3) 6px 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
</style>
