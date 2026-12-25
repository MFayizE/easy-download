<script lang="ts">
  import Dialog from "../Dialog.svelte";

  let {
    count,
    onCancel,
    onConfirm,
  }: { count: number; onCancel: () => void; onConfirm: () => void } = $props();

  const id = $props.id();
</script>

<Dialog
  title={count === 1 ? "Delete the file?" : `Delete ${count} files?`}
  role="alertdialog"
  width={420}
  describedBy={id}
  onClose={onCancel}
>
  <p {id}>
    {count === 1 ? "It is" : "They are"} deleted from the disk and removed from the list. A running download
    stops. This cannot be undone.
  </p>
  {#snippet footer()}
    <button type="button" class="btn" data-autofocus onclick={onCancel}>Cancel</button>
    <button type="button" class="btn danger" onclick={onConfirm}>Delete</button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
