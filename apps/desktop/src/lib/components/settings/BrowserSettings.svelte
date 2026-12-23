<script lang="ts">
  import { api } from "../../ipc";
  import type { Preferences } from "../../preferences.svelte";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import SidecarsTab from "../SidecarsTab.svelte";
  import BrowserRegistration from "./BrowserRegistration.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let { prefs }: { prefs: Preferences } = $props();

  const player = new Task();
</script>

<section class="panel" id={anchor("extension")}>
  <h3>Browser extension</h3>
  <BrowserRegistration />
</section>

<section class="panel" id={anchor("media-tools")}>
  <h3>Media tools</h3>
  <SidecarsTab />
</section>

<section class="panel" id={anchor("player")}>
  <h3>Media player for previews</h3>
  <div class="inline">
    <input
      type="text"
      readonly
      aria-label="Media player"
      value={prefs.mediaPlayerPath ?? ""}
      placeholder="The player of the system"
    />
    <button
      type="button"
      class="btn"
      aria-label="Browse: Media player"
      onclick={() =>
        void player.run("No program was chosen.", async () => {
          const { path } = await api.pickFile();
          if (path) prefs.update({ mediaPlayerPath: path });
        })}
    >
      Browse…
    </button>
    {#if prefs.mediaPlayerPath}
      <button type="button" class="btn" onclick={() => prefs.update({ mediaPlayerPath: null })}>
        Clear
      </button>
    {/if}
  </div>
  <TaskMessage task={player} />
</section>
