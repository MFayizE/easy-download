<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import BrandMark from "../../brand/BrandMark.svelte";
  import type { BrowserLinks } from "../../browserLinks.svelte";
  import { focusTrap, openDialogs } from "../../focusTrap";
  import { HELPERS_NOTE, HelperPick, type Helpers } from "../../helpers.svelte";
  import HelperChoice from "../HelperChoice.svelte";
  import BrowserRegistration from "../settings/BrowserRegistration.svelte";
  import StartWithComputer from "../settings/StartWithComputer.svelte";

  /** What Downdeck can use on this computer, once, when it is opened for the first time. */
  let {
    links,
    helpers,
    onSetUp,
    onClose,
  }: {
    links: BrowserLinks;
    helpers: Helpers;
    /** Loads these helper programs. The user has seen what they are. */
    onSetUp: (names: string[]) => void;
    onClose: () => void;
  } = $props();

  const pick = new HelperPick(() => helpers);
  const uid = $props.id();
  const layer = 60 + openDialogs();

  const browsers = $derived({
    ready: links.names.on.length,
    all: links.names.on.length + links.names.off.length,
  });
  const programs = $derived({
    ready: helpers.parts.filter((part) => part.ready).length,
    all: helpers.parts.length,
  });
</script>

{#snippet count(title: string, word: string, { ready, all }: { ready: number; all: number })}
  <li class:done={all > 0 && ready === all} class:some={ready > 0}>
    <strong>{title}</strong>
    <span>{all === 0 ? "Checking…" : `${ready} of ${all} ${word}`}</span>
    <span class="bars" aria-hidden="true">
      {#each { length: all }, i (i)}<i class:on={i < ready}></i>{/each}
    </span>
  </li>
{/snippet}

<div
  class="start"
  role="dialog"
  aria-modal="true"
  aria-labelledby={`${uid}-title`}
  tabindex="-1"
  style:z-index={layer}
  use:focusTrap={{ onEscape: onClose }}
>
  <aside>
    <BrandMark size={30} wordmark />
    <h1 id={`${uid}-title`}>Welcome to Downdeck</h1>
    <p>Set up two things, once. Downloads work without them, too.</p>
    <ul aria-live="polite">
      {@render count("Browsers", "connected", browsers)}
      {@render count("Helpers", "ready", programs)}
    </ul>
  </aside>

  <div class="page">
    <div class="scroll">
      <section class="panel" aria-labelledby={`${uid}-browsers`}>
        <h2 id={`${uid}-browsers`}>Connect your browsers</h2>
        <BrowserRegistration {links} />
      </section>

      <section class="panel" aria-labelledby={`${uid}-helpers`}>
        <h2 id={`${uid}-helpers`}>Add free helpers</h2>
        <p class="hint">{HELPERS_NOTE}</p>
        {#if programs.all === 0}
          <p class="hint">Waiting for the download service…</p>
        {:else}
          <HelperChoice {pick} />
        {/if}
        {#if helpers.error}<p class="message err" role="alert">{helpers.error}</p>{/if}
        {#if helpers.busy}
          {@const now = helpers.loading}
          <div class="loading" role="status">
            <span>
              {now ? `Getting ${now.label}` : "Starting"}{now?.percent == null ? "…" : `, ${now.percent}%`}
            </span>
            <progress aria-label="Progress of the helpers" max="100" value={now?.percent ?? undefined}
            ></progress>
          </div>
        {:else if helpers.missing.length > 0}
          <button
            type="button"
            class="btn primary"
            disabled={pick.names.length === 0}
            onclick={() => onSetUp(pick.names)}
          >
            {pick.action}
          </button>
        {/if}
      </section>
    </div>

    <footer>
      <div>
        <StartWithComputer tick />
        <span class="hint">You can change all of this later in Settings.</span>
      </div>
      <button type="button" class="btn primary" data-autofocus onclick={onClose}>
        <span>Start using Downdeck</span>
        <Icon name="chevron-right" size={16} />
      </button>
    </footer>
  </div>
</div>

<style>
  .start {
    position: fixed;
    inset: 0;
    display: grid;
    grid-template-columns: 280px minmax(0, 1fr);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: var(--fs-sm);
    line-height: 1.5;
  }
  /* The ink panel of the installer, with the colours of the deck. */
  aside {
    --accent: var(--deck-accent);
    --text-primary: var(--deck-text);

    display: flex;
    flex-direction: column;
    align-items: flex-start;
    padding: var(--sp-6) var(--sp-5);
    background: var(--deck-bg);
    color: var(--deck-muted);
    overflow-y: auto;
  }
  h1,
  h2 {
    margin: 0;
    font-weight: var(--fw-bold);
    letter-spacing: -0.015em;
  }
  h1 {
    margin-top: var(--sp-6);
    color: var(--deck-text);
    font-size: 26px;
    line-height: 32px;
  }
  h2 {
    font-size: var(--fs-xl);
    line-height: 28px;
  }
  aside p {
    margin: var(--sp-2) 0 var(--sp-6);
  }
  aside ul {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
    width: 100%;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  aside li {
    display: grid;
    grid-template-columns: 1fr auto;
    row-gap: var(--sp-2);
    font-variant-numeric: tabular-nums;
  }
  aside strong {
    color: var(--deck-text);
    font-weight: var(--fw-semibold);
  }
  aside li.some > span {
    color: var(--deck-text);
  }
  aside li.done > span {
    color: var(--deck-success);
  }
  .bars {
    display: flex;
    grid-column: 1 / -1;
    gap: 4px;
    min-height: 6px;
  }
  .bars i {
    flex: 1;
    height: 6px;
    border-radius: 3px;
    background: var(--deck-line);
    transition: background-color 200ms ease-out;
  }
  .bars i.on {
    background: var(--deck-success);
  }
  @media (forced-colors: active) {
    .bars i {
      border: 1px solid;
      background: Canvas;
    }
    .bars i.on {
      background: Highlight;
    }
  }
  .page {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    padding: var(--sp-6) var(--sp-6) var(--sp-5);
    overflow-y: auto;
  }
  .scroll section {
    max-width: 680px;
  }
  .loading {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-variant-numeric: tabular-nums;
  }
  footer {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-4);
    padding: var(--sp-3) var(--sp-6);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  @media (max-width: 860px) {
    .start {
      grid-template-columns: 208px minmax(0, 1fr);
    }
    aside {
      padding: var(--sp-5) var(--sp-4);
    }
    h1 {
      font-size: 21px;
      line-height: 27px;
    }
    .scroll {
      padding: var(--sp-5) var(--sp-5) var(--sp-4);
    }
    footer {
      padding: var(--sp-3) var(--sp-5);
    }
  }
</style>
