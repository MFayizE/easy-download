<script lang="ts">
  import { formatBytes } from "../../format";
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { ReceiptCheckView } from "../../types";

  let result = $state.raw<ReceiptCheckView | null>(null);
  let checkFile = $state(true);
  const task = new Task();

  /** Rust asks for the files; no path passes through this page. */
  const check = () =>
    task.run("The receipt could not be checked.", async () => {
      const found = await api.verifyReceiptFile(checkFile);
      if (!found.cancelled) result = found;
    });

  /** The daemon words this one for the command line, where `--signer` names another installation. */
  const explain = (problem: NonNullable<ReceiptCheckView["problem"]>) =>
    problem.code === "unknown_signer"
      ? "This receipt was signed by a different Downdeck installation. This one cannot confirm who made it."
      : problem.message;

  const date = (ms: number) => new Date(ms).toLocaleString();
</script>

<div class="inline choice">
  <button type="button" class="btn" disabled={task.busy} onclick={() => void check()}>
    {task.busy ? "Checking…" : "Verify receipt…"}
  </button>
  <label class="check">
    <input type="checkbox" bind:checked={checkFile} />
    <span>Also compare the downloaded file</span>
  </label>
</div>

{#if task.error}<p class="message err" role="alert">{task.error}</p>{/if}
{#if result}
  <div class="message" class:ok={result.valid} class:err={!result.valid} role="status">
    <strong>{result.valid ? "Valid" : "Not valid"}</strong>
    <span>
      {#if result.problem}
        {explain(result.problem)}
      {:else if result.fileMatches}
        This installation signed the receipt, nobody changed it, and the file is the same.
      {:else}
        This installation signed the receipt and nobody changed it. No file was compared.
      {/if}
    </span>
  </div>
  {#if result.valid && result.contents}
    <dl>
      <dt>File</dt>
      <dd>{result.contents.filename} ({formatBytes(result.contents.totalBytes)})</dd>
      <dt>From</dt>
      <dd class="mono">{result.contents.sourceUrl}</dd>
      <dt>Finished</dt>
      <dd>{result.contents.completedAt === null ? "Unknown" : date(result.contents.completedAt)}</dd>
      <dt>BLAKE3</dt>
      <dd class="mono">{result.contents.blake3}</dd>
      <dt>Publisher signature</dt>
      <dd>{result.contents.signatureStatus.replaceAll("_", " ")}</dd>
    </dl>
  {/if}
{/if}

<style>
  .choice {
    flex-wrap: wrap;
  }
  .message strong {
    display: block;
  }
  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
    font-size: var(--fs-xs);
  }
  dt {
    color: var(--text-secondary);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
</style>
