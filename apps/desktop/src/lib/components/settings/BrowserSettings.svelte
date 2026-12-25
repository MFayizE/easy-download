<script lang="ts">
  import type { BrowserLinks } from "../../browserLinks.svelte";
  import type { Helpers } from "../../helpers.svelte";
  import { api } from "../../ipc";
  import type { Preferences } from "../../preferences.svelte";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import MediaTools from "./MediaTools.svelte";
  import BrowserRegistration from "./BrowserRegistration.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let { prefs, links, helpers }: { prefs: Preferences; links: BrowserLinks; helpers: Helpers } =
    $props();

  const player = new Task();
</script>

<section class="panel" id={anchor("extension")}>
  <h3>Browser extension</h3>
  <BrowserRegistration {links} />
</section>

<section class="panel" id={anchor("media-tools")}>
  <h3>Video sites and helpers</h3>
  <MediaTools {helpers} />
</section>

<section class="panel" id={anchor("player")}>
  <h3>Media player</h3>
  <p class="hint">For the preview of a video that is still downloading.</p>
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
