<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import { browserName, developerModeAt, extensionsPage } from "../browsers";
  import { api } from "../ipc";
  import { Task } from "../task.svelte";
  import Dialog from "./Dialog.svelte";
  import TaskMessage from "./settings/TaskMessage.svelte";

  /** Helps to add the extension by hand, for a browser that has no listing in a store yet. */
  let { browser, onClose }: { browser: string; onClose: () => void } = $props();

  const POLL_MS = 2000;

  const name = $derived(browserName(browser));
  const page = $derived(extensionsPage(browser));
  let connected = $state(false);
  let folder = $state<string | null>(null);
  const task = new Task();

  $effect(() => {
    if (connected) return;
    const timer = setInterval(async () => {
      try {
        const rows = await api.nativeHostStatus([browser]);
        connected = rows.some((row) => row.lastContactMs !== null);
      } catch {
        // The next look can work.
      }
    }, POLL_MS);
    return () => clearInterval(timer);
  });

  const copy = (text: string) =>
    task.run("Copying did not work. Please select the text and copy it.", async () => {
      await navigator.clipboard.writeText(text);
      return "Copied.";
    });

  const openFolder = () =>
    task.run("The folder could not be opened.", async () => {
      folder = (await api.openExtensionFolder()).path;
    });
</script>

<Dialog title={`Add Downdeck to ${name}`} width={560} closeOnScrim={false} {onClose}>
  {#if connected}
    <p class="done" role="status">
      <Icon name="check-circle" size={20} />
      <span>{name} is connected. Its downloads now go to Downdeck.</span>
    </p>
    <div class="actions">
      <button type="button" class="btn primary" onclick={onClose}>Done</button>
    </div>
  {:else}
    <p class="hint">Three steps, only once. Downdeck notices by itself when it works.</p>
    <ol>
      <li>
        <div class="text">
          <strong>Open the extensions page</strong>
          <span class="hint">Paste this address into the address bar of {name} and press Enter.</span>
        </div>
        <div class="does">
          <code class="picture">{page}</code>
          <button type="button" class="btn small" aria-label="Copy address" onclick={() => void copy(page)}>
            <Icon name="copy" size={16} /><span>Copy</span>
          </button>
        </div>
      </li>
      <li>
        <div class="text">
          <strong>Switch on "Developer mode"</strong>
          <span class="hint">The switch is {developerModeAt(browser)}.</span>
        </div>
        <div class="does" aria-hidden="true">
          <span class="picture">Developer mode <span class="switch"></span></span>
        </div>
      </li>
      <li>
        <div class="text">
          <strong>Drag the folder onto that page</strong>
          <span class="hint">Drop "Downdeck extension" anywhere on the page.</span>
        </div>
        <div class="does">
          <button type="button" class="btn small primary" disabled={task.busy} onclick={() => void openFolder()}>
            <Icon name="folder" size={16} /><span>Show folder</span>
          </button>
        </div>
      </li>
    </ol>
    {#if folder}
      <p class="hint path">
        Dragging does not work? Press "Load unpacked" on the page and choose
        <code>{folder}</code>
        <button type="button" class="btn small" onclick={() => void copy(folder!)}>Copy path</button>
      </p>
    {/if}
    <p class="hint">
      Keep developer mode on, or {name} switches the extension off. {name} may remind you of it. Do not
      delete the folder. On a computer of your work or school, this can be blocked.
    </p>
    <TaskMessage {task} />
    <div class="actions">
      <span class="hint waiting" role="status">Waiting for the extension in {name}…</span>
      <button type="button" class="btn" onclick={onClose}>Later</button>
    </div>
  {/if}
</Dialog>

<style>
  p,
  ol {
    margin: 0;
  }
  ol {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding: 0;
    list-style: none;
    counter-reset: step;
  }
  li {
    display: grid;
    grid-template-columns: 24px 1fr;
    gap: var(--sp-1) var(--sp-2);
    counter-increment: step;
  }
  li::before {
    display: grid;
    width: 24px;
    height: 24px;
    place-items: center;
    border: var(--hairline) solid var(--line-strong);
    border-radius: 50%;
    content: counter(step);
  }
  .text {
    display: flex;
    flex-direction: column;
  }
  .does {
    display: flex;
    grid-column: 2;
    align-items: center;
    gap: var(--sp-2);
  }
  .picture {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-3);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: 999px;
    background: var(--bg-subtle);
    user-select: text;
  }
  .switch {
    display: inline-flex;
    justify-content: flex-end;
    width: 28px;
    padding: 2px;
    border-radius: 999px;
    background: var(--accent);
  }
  .switch::after {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--bg-surface);
    content: "";
  }
  .path code {
    overflow-wrap: anywhere;
    user-select: text;
  }
  .done {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .waiting {
    flex: 1;
  }
</style>
