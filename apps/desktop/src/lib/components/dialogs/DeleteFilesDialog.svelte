<script lang="ts">
  import Dialog from "../Dialog.svelte";

  let {
    count,
    forGood = false,
    onCancel,
    onConfirm,
  }: {
    count: number;
    /** There is no recycle bin that can take the files. */
    forGood?: boolean;
    onCancel: () => void;
    onConfirm: () => void;
  } = $props();

  const id = $props.id();
  const bin = navigator.userAgent.includes("Windows") ? "recycle bin" : "trash";
  const one = $derived(count === 1);
  const files = $derived(one ? "the file" : `${count} files`);
</script>

<Dialog
  title={forGood ? `Delete ${files} for good?` : `Delete ${files}?`}
  role="alertdialog"
  width={420}
  describedBy={id}
  onClose={onCancel}
>
  <p {id}>
    {#if forGood}
      The {bin} cannot take {one ? "it" : "them"}, for example because of the drive or the size. This cannot
      be undone.
    {:else}
      {one ? "It goes" : "They go"} to the {bin} and {one ? "leaves" : "leave"} the list. A download that is
      not complete stops, and its part is deleted.
    {/if}
  </p>
  {#snippet footer()}
    <button type="button" class="btn" data-autofocus onclick={onCancel}>Cancel</button>
    <button type="button" class="btn danger" onclick={onConfirm}>
      {forGood ? "Delete for good" : "Delete"}
    </button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
