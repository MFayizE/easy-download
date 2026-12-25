<script lang="ts">
  import BrandMark from "../../brand/BrandMark.svelte";
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import type { SetupHint } from "../../browsers";
  import { keysHere } from "../../shortcuts";

  let {
    firstRun,
    setup,
    helpersReady,
    onAdd,
    onConnectBrowser,
    onChooseFolder,
    onSetupMedia,
    onDismiss,
  }: {
    /** Shows the first steps. */
    firstRun: boolean;
    /** How far the browsers are. `null` until it is known. */
    setup: SetupHint | null;
    helpersReady: boolean;
    onAdd: () => void;
    onConnectBrowser: () => void;
    onChooseFolder: () => void;
    onSetupMedia: () => void;
    onDismiss: () => void;
  } = $props();
</script>

{#snippet step(icon: IconName, title: string, text: string, run: () => void)}
  <li>
    <button type="button" onclick={run}>
      <span class="step-icon" class:done={icon === "check-circle"}><Icon name={icon} size={20} /></span>
      <span class="about">
        <strong>{title}</strong>
        <span class="hint">{text}</span>
      </span>
      <Icon name="chevron-right" size={16} />
    </button>
  </li>
{/snippet}

<div class="empty">
  <div class="column">
    <!-- The empty deck of the brand kit: the faded symbol over its base. -->
    <div class="art" aria-hidden="true">
      <span><BrandMark size={72} /></span>
      <i></i>
    </div>
    <h2>Your deck is empty</h2>
    <p>Paste a link with <kbd>{keysHere("Ctrl+V")}</kbd>, or drop it anywhere in this window.</p>
    <button type="button" class="btn primary" data-focus-fallback onclick={onAdd}>
      <Icon name="plus" size={16} />
      <span>Add download</span>
    </button>

    {#if firstRun}
      <section aria-label="First steps">
        <div class="head">
          <h3>First steps</h3>
          <button
            type="button"
            class="btn ghost small"
            aria-label="Dismiss first steps"
            onclick={onDismiss}
          >
            Hide
          </button>
        </div>
        <ul>
          {@render step(
            setup?.done ? "check-circle" : "globe",
            setup?.title ?? "Connect your browser",
            setup?.text ?? "Then Downdeck takes over what you download there.",
            onConnectBrowser,
          )}
          {@render step(
            "folder",
            "Choose the default folder",
            "New downloads go there, unless a routing rule says otherwise.",
            onChooseFolder,
          )}
          {@render step(
            helpersReady ? "check-circle" : "video",
            helpersReady ? "Video sites are set up" : "Set up video sites",
            helpersReady
              ? "Videos from sites like YouTube can be saved."
              : "Free helpers are needed for sites like YouTube. You see them before anything is loaded.",
            onSetupMedia,
          )}
        </ul>
      </section>
    {/if}
  </div>
</div>

<style>
  .empty {
    display: flex;
    flex: 1;
    min-height: 0;
    padding: var(--sp-5) var(--sp-4);
    overflow-y: auto;
  }
  .column {
    display: flex;
    flex-direction: column;
    align-items: center;
    width: min(440px, 100%);
    margin: auto;
    text-align: center;
  }
  .art {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-2);
    margin-bottom: var(--sp-4);
  }
  .art span {
    opacity: 0.22;
  }
  .art i {
    width: 132px;
    height: 8px;
    border-radius: 4px;
    background: var(--line-hairline);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: var(--fw-bold);
    letter-spacing: -0.015em;
    line-height: 28px;
  }
  p {
    margin: var(--sp-1) 0 var(--sp-4);
    color: var(--text-secondary);
    line-height: 1.5;
  }
  section {
    width: 100%;
    margin-top: var(--sp-6);
    text-align: left;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 2px;
  }
  h3 {
    margin: 0;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    border-top: var(--hairline) solid var(--line-hairline);
  }
  li button {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    width: 100%;
    padding: 10px var(--sp-2);
    border: 0;
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  li button:hover {
    background: var(--bg-hover);
  }
  li button:focus-visible {
    outline-offset: -2px;
  }
  li button > :global(.icon) {
    flex: none;
    color: var(--text-muted);
  }
  .step-icon {
    display: flex;
    color: var(--accent);
  }
  .step-icon.done {
    color: var(--status-success);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    font-size: var(--fs-sm);
  }
  strong {
    font-weight: var(--fw-semibold);
  }
</style>
