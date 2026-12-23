<script lang="ts">
  import Dialog from "../components/Dialog.svelte";

  let open = $state(false);
  let second = $state(false);
</script>

<button onclick={() => (open = true)}>Opener</button>
<button data-focus-fallback>Fallback</button>

{#if open}
  <Dialog title="First" onClose={() => (open = false)}>
    <input aria-label="Name" data-autofocus />
    <details>
      <summary>More</summary>
      <button>Hidden</button>
    </details>
    <button onclick={() => (second = true)}>Next</button>
  </Dialog>
{/if}
{#if second}
  <Dialog title="Second" onClose={() => (second = false)}>
    <button
      onclick={() => {
        open = false;
        second = false;
      }}>Close both</button
    >
  </Dialog>
{/if}
