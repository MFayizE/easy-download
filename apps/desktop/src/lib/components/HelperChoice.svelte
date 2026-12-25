<script lang="ts">
  import type { HelperPick } from "../helpers.svelte";
  import StateIcon from "./StateIcon.svelte";

  /** The helper programs with what they are for: a tick for what is missing, a check for the rest. */
  let { pick }: { pick: HelperPick } = $props();
  const uid = $props.id();
</script>

<ul>
  {#each pick.groups as group, i (group.title)}
    <li>
      <label>
        {#if group.state === "missing"}
          <input
            type="checkbox"
            aria-label={group.title}
            aria-describedby={`${uid}-${i}`}
            disabled={pick.helpers.busy}
            checked={group.ticked}
            onchange={() => pick.toggle(group.title)}
          />
        {:else}
          <StateIcon tone={group.state === "ready" ? "ok" : ""} />
        {/if}
        <span>
          <span class="name">
            <strong>{group.title}</strong>
            {#if group.state === "ready"}<span class="badge ok">Ready</span>{/if}
          </span>
          <span id={`${uid}-${i}`}>
            <span class="hint">{group.text}</span>
            {#if group.state === "missing"}
              <span class="hint">{group.licence}</span>
            {:else if group.state === "by_hand"}
              <span class="hint">
                It comes from the package manager of your system. Choose it afterwards in Settings, Browser
                and video.
              </span>
            {/if}
          </span>
        </span>
      </label>
    </li>
  {/each}
</ul>

<style>
  ul {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  label {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-3);
  }
  label:has(input:enabled) {
    cursor: pointer;
  }
  input {
    flex: none;
    margin: 2px;
  }
  .name {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .hint {
    display: block;
  }
  .hint + .hint {
    margin-top: 2px;
  }
</style>
