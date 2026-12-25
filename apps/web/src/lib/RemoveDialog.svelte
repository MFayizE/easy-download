<script lang="ts">
  import Dialog from "./components/Dialog.svelte";
  import type { Row } from "./types";

  let {
    row,
    onCancel,
    onConfirm,
  }: { row: Row; onCancel: () => void; onConfirm: () => void } = $props();

  const id = $props.id();
  // The state when the question was asked: the text must not change while somebody reads it.
  // svelte-ignore state_referenced_locally
  const running = !["Completed", "Failed", "Cancelled"].includes(row.state);
</script>

<Dialog
  title="Remove this download?"
  subtitle={row.filename}
  role="alertdialog"
  width={420}
  describedBy={id}
  onClose={onCancel}
>
  <p {id}>
    {#if running}The transfer stops and the download is removed from the list.{:else}The download is
      removed from the list.{/if}
    Files on the server's disk are not deleted.
  </p>
  {#snippet footer()}
    <button type="button" class="btn" data-autofocus onclick={onCancel}>Keep</button>
    <button type="button" class="btn danger" onclick={onConfirm}>Remove from list</button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
