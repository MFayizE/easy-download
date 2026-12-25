<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { messageOf } from "../../errors";
  import { canHavePassword } from "../../fileKind";
  import { usable, type Helpers } from "../../helpers.svelte";
  import { api } from "../../ipc";
  import { canOpen } from "../../rowState";
  import type { DownloadRow } from "../../types";
  import Dialog from "../Dialog.svelte";
  import PasswordInput from "../PasswordInput.svelte";

  let {
    rows,
    helpers,
    onStarted,
    onClose,
  }: {
    rows: DownloadRow[];
    helpers: Helpers;
    onStarted: (ids: string[]) => void;
    onClose: () => void;
  } = $props();

  const uid = $props.id();
  /** What is left to do: after an error, the rest can be tried again. */
  let left = $state.raw(untrack(() => rows));
  let password = $state("");
  let remember = $state(false);
  let deleteArchive = $state(false);
  let saved = $state.raw<string[]>([]);
  let busy = $state(false);
  let error = $state<string | null>(null);

  const several = $derived(left.length > 1);
  const complete = $derived(left.filter(canOpen).length);
  const withPassword = $derived(left.some((row) => canHavePassword(row.filename)));
  /** Downdeck reads all other formats itself. */
  const noProgram = $derived(
    left.some((row) => /\.rar$/i.test(row.filename)) &&
      helpers.rows.length > 0 &&
      !["unrar", "7z"].some((name) => usable(helpers.row(name))),
  );
  const when = $derived.by(() => {
    if (complete === left.length) return "The files go";
    if (complete === 0) return "As soon as it is complete, the files go";
    return "Complete archives now, the others as soon as they are complete: the files go";
  });

  onMount(() => {
    void helpers.load().catch(() => {});
    api.getPostprocSettings().then(
      ({ settings, vault_configured }) => {
        deleteArchive = settings.delete_archive_after_extract;
        saved = vault_configured.archive_passwords;
      },
      () => {},
    );
  });

  async function chooseProgram() {
    error = null;
    try {
      const { path } = await api.pickFile();
      if (!path) return;
      const name = /unrar[^\\/]*$/i.test(path) ? "unrar" : "7z";
      await api.approveSidecarPath({ name, path, variant: "upstream" });
      await helpers.load();
    } catch (err) {
      error = messageOf(err, "This program cannot be used.");
    }
  }

  /** The website names the password. The settings show the names only. */
  function savePassword(): Promise<void> {
    const url = left[0]?.url ?? "";
    const site = (URL.canParse(url) && new URL(url).hostname.replace(/^www\./, "")) || "Archive";
    let label = site;
    for (let n = 2; saved.includes(label); n += 1) label = `${site} ${n}`;
    return api.vaultSetSecret({ kind: "archive_password", secret: password, label });
  }

  async function submit() {
    if (busy) return;
    busy = true;
    error = null;
    const started: string[] = [];
    const failed: DownloadRow[] = [];
    try {
      if (remember && password) {
        await savePassword();
        remember = false;
      }
      for (const row of left) {
        const secret = password !== "" && canHavePassword(row.filename);
        try {
          await api.extractDownload({ id: row.id, deleteArchive, ...(secret && { password }) });
          started.push(row.id);
        } catch (err) {
          failed.push(row);
          error ??= messageOf(err, "The archive could not be extracted.");
        }
      }
      if (started.length > 0) onStarted(started);
      if (failed.length === 0) onClose();
      else left = failed;
    } catch (err) {
      error = messageOf(err, "The password could not be saved.");
    } finally {
      busy = false;
    }
  }
</script>

<Dialog
  title={several ? `Extract ${left.length} archives` : "Extract archive"}
  subtitle={several ? undefined : left[0]?.filename}
  width={440}
  describedBy={`${uid}-text`}
  {onClose}
  onSubmit={() => void submit()}
>
  <p id={`${uid}-text`}>
    {when} into a new folder beside {several ? "each archive" : "the archive"}.
  </p>
  {#if noProgram}
    <div class="message warn inline">
      <span class="grow">For RAR archives, Downdeck uses UnRAR or 7-Zip from this computer.</span>
      <button type="button" class="btn small" onclick={() => void chooseProgram()}>
        Choose program…
      </button>
    </div>
  {/if}
  {#if withPassword}
    <div class="field">
      <label for={`${uid}-password`}>Password <span class="optional">(optional)</span></label>
      <PasswordInput
        id={`${uid}-password`}
        bind:value={password}
        placeholder="Only if the archive has one"
        describedBy={`${uid}-hint`}
      />
      <span class="hint" id={`${uid}-hint`}>
        {#if password && complete < left.length}
          It is not written down. If Downdeck restarts before that, you are asked again.
        {:else if saved.length > 0}
          Without one, your saved passwords are tried ({saved.length}).
        {:else}
          If you do not know whether it has one, try without.
        {/if}
      </span>
    </div>
    {#if password}
      <label class="check">
        <input type="checkbox" bind:checked={remember} />
        <span>Save this password and try it on other archives</span>
      </label>
    {/if}
  {/if}
  <label class="check">
    <input type="checkbox" bind:checked={deleteArchive} />
    <span>Delete {several ? "the archives" : "the archive"} afterwards</span>
  </label>
  {#if error}<p class="message err" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <button type="button" class="btn" onclick={onClose}>Cancel</button>
    <button type="submit" class="btn primary" data-autofocus disabled={busy || noProgram}>
      {complete === 0 ? "Extract when done" : "Extract"}
    </button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
  .grow {
    flex: 1;
  }
</style>
