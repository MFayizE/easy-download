<script lang="ts">
  import { keysHere, SHORTCUTS } from "../shortcuts";
  import Dialog from "./Dialog.svelte";

  let { onClose }: { onClose: () => void } = $props();
</script>

<Dialog title="Keyboard shortcuts" width={720} {onClose}>
  <div class="columns">
    {#each SHORTCUTS as { group, items } (group)}
      <section>
        <h3>{group}</h3>
        <dl>
          {#each items as { keys, label } (keys)}
            <div>
              <dt>{label}</dt>
              <dd><kbd>{keysHere(keys)}</kbd></dd>
            </div>
          {/each}
        </dl>
      </section>
    {/each}
  </div>
</Dialog>

<style>
  .columns {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: var(--sp-5);
  }
  h3 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  dl {
    margin: 0;
  }
  dl div {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    min-height: 28px;
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  dt {
    color: var(--text-secondary);
  }
  dd {
    margin: 0;
    text-align: right;
  }
</style>
