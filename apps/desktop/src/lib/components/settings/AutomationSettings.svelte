<script lang="ts">
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { PostProcSettingsDto } from "../../types";
  import ArchivePasswords from "./ArchivePasswords.svelte";
  import SettingsForm from "./SettingsForm.svelte";
  import SwitchRow from "./SwitchRow.svelte";
  import TaskMessage from "./TaskMessage.svelte";
  import Webhooks from "./Webhooks.svelte";

  let settings = $state.raw<PostProcSettingsDto | null>(null);
  let passwordNames = $state.raw<string[]>([]);
  let runs = $state(false);
  let program = $state("");
  let args = $state("");
  const task = new Task();
  const hook = new Task();

  function show(next: PostProcSettingsDto) {
    settings = next;
    runs = next.hook.enabled;
    program = next.hook.executable;
    args = next.hook.args_template.join("\n");
  }
  async function readPasswordNames() {
    passwordNames = (await api.getPostprocSettings()).vault_configured.archive_passwords;
  }
  void task.run("Could not load the automation settings.", async () => {
    const found = await api.getPostprocSettings();
    show(found.settings);
    passwordNames = found.vault_configured.archive_passwords;
  });

  const argList = $derived(
    args
      .split(/\r?\n/)
      .map((arg) => arg.trim())
      .filter(Boolean),
  );
  const hookChanged = $derived(
    settings !== null &&
      (runs !== settings.hook.enabled ||
        program !== settings.hook.executable ||
        argList.join("\n") !== settings.hook.args_template.join("\n")),
  );

  /** The daemon takes all of these settings at once; other sections may have changed theirs. */
  async function update(change: (now: PostProcSettingsDto) => Partial<PostProcSettingsDto>) {
    const { settings: now } = await api.getPostprocSettings();
    return (await api.updatePostprocSettings({ ...now, ...change(now) })).settings;
  }

  const change = (patch: Partial<PostProcSettingsDto>) =>
    task.run("Could not save the automation settings.", async () => {
      settings = await update(() => patch);
    });

  const saveHook = () =>
    hook.run("Could not save the program.", async () => {
      show(
        await update((now) => ({
          hook: { ...now.hook, enabled: runs, executable: program, args_template: argList },
        })),
      );
      return "Program saved.";
    });
</script>

<section class="panel" id={anchor("extract")}>
  <h3>After a download</h3>
  {#if settings}
    <SwitchRow
      label="Extract all archives"
      hint="Each one into a new folder beside it. You can also choose this for one download, in the list and when you add or save it."
      checked={settings.auto_extract}
      disabled={task.busy}
      onChange={(auto_extract) => change({ auto_extract })}
    />
    {#if settings.auto_extract}
      <SwitchRow
        label="Delete the archive afterwards"
        hint="Never when a checksum did not match."
        checked={settings.delete_archive_after_extract}
        disabled={task.busy}
        onChange={(delete_archive_after_extract) => change({ delete_archive_after_extract })}
      />
    {/if}
    <ArchivePasswords names={passwordNames} onChanged={readPasswordNames} />
    <SwitchRow
      label="Look for a checksum on the same website"
      hint="A .sha256 or .sha512 file beside the download is used to check it."
      checked={settings.sibling_checksum_autofetch}
      disabled={task.busy}
      onChange={(sibling_checksum_autofetch) => change({ sibling_checksum_autofetch })}
    />
  {/if}
  <TaskMessage {task} />
  {#if settings}
    <details class="advanced" id={anchor("hook")}>
      <summary>Advanced: run a program</summary>
      <SettingsForm
        task={hook}
        changed={hookChanged}
        save="Save program"
        onSave={() => void saveHook()}
      >
        <label class="check">
          <input type="checkbox" bind:checked={runs} />
          <span>Run this program after each download</span>
        </label>
        <div class="inline">
          <input
            type="text"
            readonly
            aria-label="Program"
            value={program}
            placeholder="No program chosen"
          />
          <button
            type="button"
            class="btn"
            aria-label="Browse: Program"
            onclick={() =>
              void hook.run("No program was chosen.", async () => {
                program = (await api.pickFile()).path ?? program;
              })}
          >
            Browse…
          </button>
        </div>
        <label class="field">
          <span>Arguments, one in each line</span>
          <textarea class="mono" rows="3" bind:value={args}></textarea>
          <span class="hint">
            {"{file}, {dir}, {filename}, {sha256} and {blake3}"} are filled in. The program gets the
            arguments as they are; no shell reads them.
          </span>
        </label>
      </SettingsForm>
    </details>
  {/if}
</section>

<Webhooks webhooks={settings?.webhooks ?? []} {update} onChanged={(next) => (settings = next)} />
