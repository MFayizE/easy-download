<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { messageOf } from "../../errors";
  import { fileIcon } from "../../fileKind";
  import { parseClock } from "../../format";
  import { usable, type Helpers } from "../../helpers.svelte";
  import { api } from "../../ipc";
  import type { DownloadRow, MediaRecipe } from "../../types";
  import ChoiceCards from "../ChoiceCards.svelte";
  import Dialog from "../Dialog.svelte";

  let {
    row,
    helpers,
    onStarted,
    onGetHelper,
    onClose,
  }: {
    row: DownloadRow;
    helpers: Helpers;
    onStarted: (ids: string[]) => void;
    /** Opens what loads FFmpeg. */
    onGetHelper: () => void;
    onClose: () => void;
  } = $props();

  interface Choice {
    value: "mp3" | "mp4" | "cut";
    label: string;
    hint: string;
  }

  /** What the file can become. It is the same file as long as the dialog is open. */
  const choices = untrack((): Choice[] => {
    const isVideo = fileIcon(row) === "video";
    const found: (Choice | false)[] = [
      !/\.mp3$/i.test(row.filename) && {
        value: "mp3",
        label: "Sound as MP3",
        hint: isVideo ? "Without the picture. Plays on every device." : "Plays on every device.",
      },
      isVideo &&
        !/\.mp4$/i.test(row.filename) && {
          value: "mp4",
          label: "Video as MP4",
          hint: "Plays on phones, TVs and in every browser.",
        },
      {
        value: "cut",
        label: "Only a part",
        hint: "Same quality. The part can begin a few seconds early.",
      },
    ];
    return found.filter((choice): choice is Choice => !!choice);
  });

  let kind = $state(choices[0]?.value ?? "cut");
  let from = $state("0:00");
  let to = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);

  const noProgram = $derived(helpers.rows.length > 0 && !usable(helpers.row("ffmpeg")));

  onMount(() => void helpers.load().catch(() => {}));

  function recipe(): MediaRecipe {
    if (kind !== "cut") return { kind };
    const start_secs = parseClock(from);
    const end_secs = parseClock(to);
    if (start_secs === null || end_secs === null) {
      throw { message: "Enter both times, for example 1:30 or 1:02:03." };
    }
    if (end_secs <= start_secs) throw { message: "The end must be after the start." };
    return { kind, start_secs, end_secs };
  }

  async function submit() {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await api.workOnMedia(row.id, recipe());
      onStarted([row.id]);
      onClose();
    } catch (err) {
      error = messageOf(err, "The file could not be converted.");
    } finally {
      busy = false;
    }
  }
</script>

<Dialog
  title="Convert or cut"
  subtitle={row.filename}
  width={440}
  {onClose}
  onSubmit={() => void submit()}
>
  {#if noProgram}
    <div class="message warn inline">
      <span class="grow">This needs FFmpeg, a free helper that is not there yet.</span>
      <button type="button" class="btn small" onclick={onGetHelper}>Get FFmpeg…</button>
    </div>
  {/if}
  <ChoiceCards label="What to make" options={choices} bind:value={kind} />
  {#if kind === "cut"}
    <div class="grid2 times">
      <label class="field">
        <span>From</span>
        <input type="text" bind:value={from} placeholder="0:00" autocomplete="off" />
      </label>
      <label class="field">
        <span>To</span>
        <input type="text" bind:value={to} placeholder="1:30" autocomplete="off" />
      </label>
    </div>
  {/if}
  <p class="hint">The new file goes beside this one, which does not change.</p>
  {#if error}<p class="message err" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <button type="button" class="btn" onclick={onClose}>Cancel</button>
    <button type="submit" class="btn primary" data-autofocus disabled={busy || noProgram}>
      {kind === "cut" ? "Cut" : "Convert"}
    </button>
  {/snippet}
</Dialog>

<style>
  .times {
    grid-template-columns: 1fr 1fr;
  }
  p {
    margin: 0;
  }
  .grow {
    flex: 1;
  }
</style>
