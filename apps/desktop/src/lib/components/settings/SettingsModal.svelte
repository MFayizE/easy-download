<script lang="ts">
  import { tick, untrack } from "svelte";
  import Icon from "../../brand/Icon.svelte";
  import type { BrowserLinks } from "../../browserLinks.svelte";
  import type { Helpers } from "../../helpers.svelte";
  import { api } from "../../ipc";
  import type { NewVersion } from "../../newVersion.svelte";
  import type { Preferences } from "../../preferences.svelte";
  import {
    anchor,
    searchSettings,
    SECTIONS,
    sectionOf,
    type SectionId,
    type SettingsTarget,
  } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type {
    PortableStatus,
    SessionPowerAction,
    SettingsPatchDto,
    SettingsViewDto,
  } from "../../types";
  import Dialog from "../Dialog.svelte";
  import RemotesSettings from "./RemotesSettings.svelte";
  import AboutSettings from "./AboutSettings.svelte";
  import BrowserSettings from "./BrowserSettings.svelte";
  import GeneralSettings from "./GeneralSettings.svelte";
  import NetworkSettings from "./NetworkSettings.svelte";
  import RoutingSettings from "./RoutingSettings.svelte";
  import SecuritySettings from "./SecuritySettings.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    target,
    prefs,
    links,
    helpers,
    newVersion,
    portable,
    powerAction,
    onPowerAction,
    onChanged,
    onOpenShortcuts,
    onClose,
  }: {
    /** What to show first: a section or one setting. */
    target: SettingsTarget;
    prefs: Preferences;
    links: BrowserLinks;
    helpers: Helpers;
    newVersion: NewVersion;
    portable: PortableStatus | null;
    powerAction: SessionPowerAction;
    onPowerAction: (action: SessionPowerAction) => void;
    /** The daemon has new limits. */
    onChanged: () => void;
    onOpenShortcuts: () => void;
    onClose: () => void;
  } = $props();

  let active = $state<SectionId>("general");
  // A section stays in the document once it was open, so that nothing typed there is lost.
  let opened = $state<SectionId[]>([]);
  let query = $state("");
  let body = $state<HTMLElement | null>(null);
  let settings = $state.raw<SettingsViewDto | null>(null);

  const matches = $derived(searchSettings(query));
  const loading = new Task();
  const loaded = loading.run("The settings could not be read.", async () => {
    settings = await api.getSettings();
  });

  async function save(patch: SettingsPatchDto) {
    settings = await api.updateSettings(patch);
    onChanged();
    return settings;
  }

  /** Opens a section, or the section of one setting, and goes to that setting. */
  async function show(to: SettingsTarget) {
    active = sectionOf(to);
    if (!opened.includes(active)) opened.push(active);
    query = "";
    await loaded;
    await tick();
    body?.querySelector("[data-found]")?.removeAttribute("data-found");
    const found = to === active ? null : document.getElementById(anchor(to as never));
    if (!found) {
      body?.scrollTo?.(0, 0);
      return;
    }
    for (let at = found.closest("details"); at; at = at.parentElement?.closest("details") ?? null) {
      at.open = true;
    }
    found.setAttribute("data-found", "");
    found.scrollIntoView?.({ block: "center" });
    const control = "input, select, textarea, button, summary";
    const field = found.matches(control) ? found : found.querySelector<HTMLElement>(control);
    if (!field) found.tabIndex = -1;
    (field ?? found).focus();
  }

  $effect(() => {
    const to = target;
    untrack(() => void show(to));
  });

  function onSearchKey(e: KeyboardEvent) {
    const first = matches[0];
    if (e.key !== "Enter" || !first) return;
    e.preventDefault();
    void show(first.id);
  }

  function onEscape() {
    if (query) query = "";
    else onClose();
  }
</script>

<Dialog title="Settings" width={920} flush {onClose} {onEscape}>
  <div class="layout">
    <nav aria-label="Settings sections">
      <div class="search">
        <Icon name="search" size={16} />
        <input
          type="search"
          data-autofocus
          class="input"
          aria-label="Search settings"
          placeholder="Search settings"
          bind:value={query}
          onkeydown={onSearchKey}
        />
      </div>
      {#if query.trim()}
        <p class="hint" role="status">
          {matches.length === 0 ? "No setting found." : `${matches.length} found`}
        </p>
        {#each matches as match (match.id)}
          <button type="button" class="entry" onclick={() => void show(match.id)}>
            <span>
              {match.label}
              <small>{match.section}</small>
            </span>
          </button>
        {/each}
      {:else}
        {#each SECTIONS as section (section.id)}
          <button
            type="button"
            class="entry"
            aria-current={active === section.id ? "page" : undefined}
            onclick={() => void show(section.id)}
          >
            <Icon name={section.icon} size={16} />
            <span>{section.label}</span>
          </button>
        {/each}
      {/if}
    </nav>

    <div class="body" bind:this={body}>
      {#each SECTIONS as { id, label } (id)}
        {#if opened.includes(id)}
          <section aria-label={label} hidden={active !== id}>
            {#if id === "general" || id === "network"}
              <TaskMessage task={loading} />
              {#if settings && id === "general"}
                <GeneralSettings {settings} {prefs} onSave={save} />
              {:else if settings}
                <NetworkSettings {settings} onSave={save} {onChanged} />
              {/if}
            {:else if id === "routing"}
              <RoutingSettings {settings} onSave={save} {powerAction} {onPowerAction} />
            {:else if id === "browser"}
              <BrowserSettings {prefs} {links} {helpers} />
            {:else if id === "security"}
              <SecuritySettings />
            {:else if id === "remotes"}
              <RemotesSettings />
            {:else}
              <AboutSettings {portable} {newVersion} {onOpenShortcuts} />
            {/if}
          </section>
        {/if}
      {/each}
    </div>
  </div>
</Dialog>

<style>
  .layout {
    display: grid;
    grid-template-columns: 212px minmax(0, 1fr);
    height: min(660px, calc(100vh - 96px));
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: var(--sp-3) var(--sp-2);
    border-right: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
    overflow-y: auto;
  }
  .search {
    position: relative;
    margin-bottom: var(--sp-2);
  }
  .search > :global(svg) {
    position: absolute;
    top: 7px;
    left: 9px;
    color: var(--text-muted);
    pointer-events: none;
  }
  .search .input {
    width: 100%;
    padding-left: 31px;
  }
  nav .hint {
    padding: 0 var(--sp-2) var(--sp-1);
  }
  .entry {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: none;
    min-height: 30px;
    padding: 0 9px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    text-align: left;
    cursor: pointer;
    transition:
      background-color var(--t-fast) ease,
      color var(--t-fast) ease;
  }
  .entry:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
  .entry[aria-current] {
    background: var(--bg-selected);
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .entry[aria-current] > :global(.icon) {
    color: var(--accent);
  }
  small {
    display: block;
    color: var(--text-muted);
    font-size: var(--fs-xs);
  }
  .body {
    padding: var(--sp-5);
    overflow-y: auto;
  }
  .body > section[hidden] {
    display: none;
  }
  .body :global([data-found]) {
    outline: 2px solid var(--focus-ring);
    outline-offset: 4px;
    border-radius: var(--radius-sm);
  }
  @media (max-width: 800px) {
    .layout {
      grid-template-columns: 184px minmax(0, 1fr);
    }
  }
</style>
