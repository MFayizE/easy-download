<script lang="ts">
  import Dialog from "./Dialog.svelte";

  let {
    count,
    onCancel,
    onConfirm,
  }: { count: number; onCancel: () => void; onConfirm: () => void } = $props();

  const id = $props.id();
</script>

<Dialog
  title={`Delete ${count} ${count === 1 ? "file" : "files"} from disk?`}
  role="alertdialog"
  width={420}
  describedBy={id}
  onClose={onCancel}
>
  <p {id}>This cancels any active transfer and removes the history entry.</p>
  <div class="actions">
    <button type="button" class="btn" data-autofocus onclick={onCancel}>Cancel</button>
    <button type="button" class="btn danger" onclick={onConfirm}>Delete</button>
  </div>
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
