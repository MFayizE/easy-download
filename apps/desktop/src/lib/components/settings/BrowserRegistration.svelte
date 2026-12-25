<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { BrowserLinks } from "../../browserLinks.svelte";
  import { browserName, browserStatus, isShown, listNames } from "../../browsers";
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { NativeHostPlanView, NativeHostStatusRowView } from "../../types";
  import StateIcon from "../StateIcon.svelte";
  import ExtensionGuide from "./ExtensionGuide.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let { links }: { links: BrowserLinks } = $props();

  /** An extension that was just added shows up by itself. */
  const POLL_MS = 3000;

  const rows = $derived(links.rows);
  /** The change that waits for the consent of the user. */
  let pending = $state.raw<{ plan: NativeHostPlanView; browsers: string[] } | null>(null);
  /** Browsers that share one entry, waiting for the consent to disconnect them together. */
  let leaving = $state.raw<string[] | null>(null);
  /** The browser that the extension is added to by hand. */
  let guided = $state<string | null>(null);
  const task = new Task();

  const shown = $derived(rows.filter((row) => isShown(row, rows)));
  const others = $derived(rows.filter((row) => !isShown(row, rows)));
  const toConnect = $derived(
    shown.filter((row) => browserStatus(row).step === "connect").map((row) => row.browser),
  );

  const list = (browsers: string[]) => listNames(browsers.map(browserName));

  const readStatus = () => links.load();
  void task.run("The browsers could not be checked.", readStatus);

  /** The person comes back from the browser, where the extension may work by now. */
  function onfocus() {
    if (!task.busy) void readStatus().catch(() => {});
  }

  $effect(() => {
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") onfocus();
    }, POLL_MS);
    return () => clearInterval(timer);
  });

  const preview = (browsers: string[]) =>
    task.run("The plan could not be made.", async () => {
      leaving = null;
      pending = { plan: await api.nativeHostInstallPlan(browsers), browsers };
    });

  const install = () =>
    task.run("The browser could not be connected.", async () => {
      if (!pending) return;
      const { browsers } = pending;
      await api.nativeHostInstall({ browsers, confirmed: true });
      pending = null;
      await readStatus();
      const waiting = rows.filter(
        (row) => browsers.includes(row.browser) && browserStatus(row).step === "add_extension",
      );
      const [first, ...more] = waiting;
      if (first && more.length === 0) await addExtension(first);
      return first
        ? `Downdeck is ready for ${list(browsers)}. Now add the extension there.`
        : `Connected: ${list(browsers)}.`;
    });

  async function addExtension(row: NativeHostStatusRowView) {
    if (row.extension === "store") await api.openExtensionStore(row.browser);
    else guided = row.browser;
  }

  function disconnect(row: NativeHostStatusRowView) {
    const together = shown.filter((other) => row.sharedWith.includes(other.browser));
    if (together.length === 0) return void uninstall([row.browser]);
    pending = null;
    leaving = [row.browser, ...together.map((other) => other.browser)];
  }

  const uninstall = (browsers: string[]) =>
    task.run("The connection could not be removed.", async () => {
      await api.nativeHostUninstall({ browsers, confirmed: true });
      leaving = null;
      await readStatus();
      return `Disconnected: ${list(browsers)}.`;
    });
</script>

<svelte:window {onfocus} />

<p class="hint">
  Two parts are needed: the connection, which you make here, and the Downdeck extension in the browser.
  You see each change before it is made.
</p>
<TaskMessage {task} />

{#snippet browser(row: NativeHostStatusRowView)}
  {@const status = browserStatus(row)}
  <li>
    <StateIcon tone={status.tone} />
    <div class="about">
      <span class="name">
        <strong>{browserName(row.browser)}</strong>
        <span
          class="badge"
          class:ok={status.tone === "ok"}
          class:warn={status.tone === "warn"}
          class:err={status.tone === "err"}
        >
          {status.label}
        </span>
      </span>
      <span class="hint">{status.hint}</span>
    </div>
    {#if status.step === "connect"}
      <button
        type="button"
        class="btn"
        disabled={task.busy}
        onclick={() => void preview([row.browser])}
      >
        {row.state === "stale" ? "Repair…" : "Connect…"}
      </button>
    {:else if status.step === "add_extension"}
      <button
        type="button"
        class="btn"
        disabled={task.busy}
        aria-label={`Add extension to ${browserName(row.browser)}`}
        onclick={() => void task.run("The extension could not be opened.", () => addExtension(row))}
      >
        Add extension…
      </button>
    {/if}
    {#if row.state === "installed" || row.state === "stale"}
      <button type="button" class="btn ghost" disabled={task.busy} onclick={() => disconnect(row)}>
        Disconnect
      </button>
    {/if}
  </li>
{/snippet}

<ul>
  {#each shown as row (row.browser)}{@render browser(row)}{/each}
</ul>
{#if others.length > 0}
  <details class="advanced">
    <summary>
      Not found on this computer: {others.map((row) => browserName(row.browser)).join(", ")}
    </summary>
    <ul>
      {#each others as row (row.browser)}{@render browser(row)}{/each}
    </ul>
  </details>
{/if}

{#if leaving}
  {@const browsers = leaving}
  <div class="plan" role="region" aria-label="Disconnect browsers">
    <span>{list(browsers)} use the same entry, so they are disconnected together.</span>
    <div class="actions">
      <button type="button" class="btn" onclick={() => (leaving = null)}>Cancel</button>
      <button
        type="button"
        class="btn primary"
        disabled={task.busy}
        onclick={() => void uninstall(browsers)}
      >
        Disconnect {list(browsers)}
      </button>
    </div>
  </div>
{:else if pending}
  <div class="plan" role="region" aria-label="Pending browser integration plan">
    <strong>This will be changed for {list(pending.browsers)}</strong>
    <span class="hint">Only for your user account. You can undo it here with "Disconnect".</span>
    <ul class="steps">
      {#each pending.plan.actions as action (action)}<li class="mono">{action}</li>{/each}
    </ul>
    {#if pending.plan.skippedForeign.length > 0}
      <p class="hint">
        Left alone, because another program made them: {pending.plan.skippedForeign.join(", ")}
      </p>
    {/if}
    <div class="actions">
      <button type="button" class="btn" onclick={() => (pending = null)}>Cancel</button>
      <button
        type="button"
        class="btn primary"
        disabled={task.busy}
        onclick={() => void install()}
      >
        Connect
      </button>
    </div>
  </div>
{:else}
  <div class="actions">
    <button
      type="button"
      class="btn"
      disabled={task.busy}
      onclick={() => void task.run("The browsers could not be checked.", readStatus)}
    >
      <Icon name="refresh" size={16} />
      <span>Check again</span>
    </button>
    {#if toConnect.length > 1}
      <button
        type="button"
        class="btn primary"
        disabled={task.busy}
        onclick={() => void preview(toConnect)}
      >
        Connect all…
      </button>
    {/if}
  </div>
{/if}

{#if guided}
  <ExtensionGuide
    browser={guided}
    onClose={() => {
      guided = null;
      void task.run("The browsers could not be checked.", readStatus);
    }}
  />
{/if}

<style>
  ul {
    margin: 0;
    padding: 0;
    border-top: var(--hairline) solid var(--line-hairline);
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 54px;
    padding: 6px 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-sm);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .name {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .plan {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    border-radius: var(--radius-md);
    background: var(--bg-app);
    font-size: var(--fs-sm);
  }
  .steps {
    border: 0;
  }
  .steps li {
    display: list-item;
    min-height: 0;
    padding: 0;
    margin-left: var(--sp-4);
    border: 0;
    font-size: var(--fs-xs);
    list-style: disc;
    overflow-wrap: anywhere;
  }
</style>
