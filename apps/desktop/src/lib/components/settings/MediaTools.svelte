<script lang="ts">
  import type { Helpers } from "../../helpers.svelte";
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { SidecarUpdateDto } from "../../types";
  import HelpersDialog from "../dialogs/HelpersDialog.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let { helpers }: { helpers: Helpers } = $props();

  let updates = $state.raw<Record<string, SidecarUpdateDto>>({});
  let ffmpegVariant = $state<"lgpl" | "gpl">("lgpl");
  let ffmpegAccepted = $state(false);
  let setupOpen = $state(false);
  const task = new Task();

  const rows = $derived(helpers.rows);
  const megabytes = (bytes: number) => `${Math.round(bytes / 1_000_000)} MB`;

  const read = () => helpers.load();
  void task.run("Could not read which tools there are.", read);

  /** Runs one action. The list is read again either way. */
  const act = (failed: string, action: () => Promise<string | void>) =>
    task.run(failed, async () => {
      try {
        return await action();
      } finally {
        await read();
      }
    });

  const approve = (name: string) =>
    act(`Could not use this ${name}.`, async () => {
      const { path } = await api.pickFile();
      if (!path) return;
      await api.approveSidecarPath({
        name,
        path,
        variant: name === "ffmpeg" ? ffmpegVariant : "upstream",
      });
      return `Downdeck now uses this ${name}, and only as long as the file does not change.`;
    });

  /** Only called from the accept button of the dialog. It goes on when the settings close. */
  function setUp(names: string[]) {
    setupOpen = false;
    void task.run("Could not install the helpers.", () => helpers.setUp(names));
  }

  function forgetUpdate(name: string) {
    updates = Object.fromEntries(Object.entries(updates).filter(([n]) => n !== name));
  }

  const checkUpdate = (name: string) =>
    act(`Could not check ${name} for updates.`, async () => {
      const found = await api.checkSidecarUpdate(name);
      updates = { ...updates, [name]: found };
      return found.update_available
        ? `${name} ${found.latest} is available.`
        : `${name} is up to date.`;
    });

  const installUpdate = (name: string, version: string) =>
    act(`Could not update ${name}.`, async () => {
      await api.installSidecar({ name, variant: "upstream", licenseAccepted: true, version });
      forgetUpdate(name);
      return `Updated ${name} to ${version}.`;
    });

  const rollBack = (name: string) =>
    act(`Could not go back to the older ${name}.`, async () => {
      const now = await api.rollbackSidecar(name);
      forgetUpdate(name);
      return `${name} is back on ${now.version ?? "the previous version"}.`;
    });

  const remove = (name: string) =>
    act(`Could not remove ${name}.`, async () => {
      await api.removeSidecar(name);
      return `Downdeck does not use ${name} any more.`;
    });
</script>

<div class="setting">
  <span>
    <strong>Free helpers for video</strong>
    <span class="hint">
      Sites such as YouTube need yt-dlp and Deno. FFmpeg is for the best quality, MP3 and cutting. HLS and
      DASH streams are saved by the built-in engine and need no extra tools.
    </span>
  </span>
  {#if helpers.loading}
    <span class="badge">Getting {helpers.loading.label}…</span>
  {:else if helpers.missing.length > 0}
    <button type="button" class="btn primary" disabled={task.busy} onclick={() => (setupOpen = true)}>
      Set up…
    </button>
  {:else if rows.length > 0}
    <span class="badge ok">Ready</span>
  {/if}
</div>
{#if helpers.loading}
  <progress
    aria-label={`Loading ${helpers.loading.label}`}
    max="100"
    value={helpers.loading.percent ?? undefined}
  ></progress>
{/if}
{#if rows.length > 0}
  <ul class="parts" aria-label="Helpers">
    {#each helpers.parts as part (part.name)}
      <li>
        {part.label}
        <span class="badge" class:ok={part.ready}>{part.ready ? "Ready" : "Not there"}</span>
      </li>
    {/each}
  </ul>
{/if}
<TaskMessage {task} />

{#if rows.length > 0}
  <details class="advanced">
    <summary>All tools</summary>
    <p class="hint">
      None of them is part of Downdeck. Before each use, a tool is compared with the SHA-256 that it had
      when you agreed to it.
    </p>
    <ul>
      {#each rows as row (row.name)}
        {@const update = updates[row.name]}
        <li>
          <div class="head">
            <strong>{row.name}</strong>
            {#if row.version}<span class="hint">{row.version}</span>{/if}
            {#if row.below_minimum}
              <span class="badge warn">Not used: {row.minimum_version} or newer is needed</span>
            {:else if row.installed}
              <span class="badge ok">In use</span>
            {/if}
          </div>
          <span class="hint">{row.license_disclosure}</span>
          {#if row.installed && row.path}<span class="hint path">{row.path}</span>{/if}
          {#if row.name === "ffmpeg" && !row.installed}
            <div class="ffmpeg">
              <select class="input" aria-label="Variant of FFmpeg" bind:value={ffmpegVariant}>
                <option value="lgpl">LGPLv2.1+</option>
                <option value="gpl">GPLv3, with more codecs</option>
              </select>
              <label class="check">
                <input type="checkbox" bind:checked={ffmpegAccepted} />
                <span>I accept the {ffmpegVariant.toUpperCase()} license</span>
              </label>
            </div>
          {/if}
          <div class="buttons">
            {#if row.installed && row.managed_install}
              {#if update?.update_available}
                <button
                  type="button"
                  class="btn small primary"
                  disabled={task.busy}
                  onclick={() => void installUpdate(row.name, update.latest)}
                >
                  Install update {update.latest} ({megabytes(update.download_bytes)})
                </button>
              {:else}
                <button
                  type="button"
                  class="btn small"
                  disabled={task.busy}
                  onclick={() => void checkUpdate(row.name)}
                >
                  Check for update
                </button>
              {/if}
            {/if}
            {#if row.previous_version}
              <button
                type="button"
                class="btn small"
                disabled={task.busy}
                onclick={() => void rollBack(row.name)}
              >
                Roll back to {row.previous_version}
              </button>
            {/if}
            <button
              type="button"
              class="btn small"
              disabled={task.busy || (row.name === "ffmpeg" && !row.installed && !ffmpegAccepted)}
              aria-label={`Use my own ${row.name}`}
              onclick={() => void approve(row.name)}
            >
              Use my own…
            </button>
            {#if row.installed}
              <button
                type="button"
                class="btn ghost small"
                disabled={task.busy}
                onclick={() => void remove(row.name)}
              >
                Remove
              </button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  </details>
{/if}

{#if setupOpen}
  <HelpersDialog {helpers} onDecline={() => (setupOpen = false)} onAccept={setUp} />
{/if}

<style>
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 10px 0;
    border-top: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-sm);
  }
  .parts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2) var(--sp-4);
  }
  .parts li {
    flex-direction: row;
    align-items: center;
    gap: var(--sp-2);
    padding: 0;
    border: 0;
  }
  .head,
  .buttons,
  .ffmpeg {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }
  .buttons {
    margin-top: 4px;
  }
  .path {
    overflow-wrap: anywhere;
    user-select: text;
  }
</style>
