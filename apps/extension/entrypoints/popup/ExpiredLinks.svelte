<script lang="ts">
  import { ask } from "../../src/lib/ask";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { formatAge } from "../../src/lib/format";
  import type { AttentionSummary } from "../../src/lib/types";

  let {
    items,
    count,
    busy,
    act,
  }: {
    items: AttentionSummary[];
    /** All of them; `items` has only the newest. */
    count: number;
    busy: boolean;
    /** Runs one command at a time, and shows the sentence that it returns. */
    act: (run: () => Promise<string>, failed?: string) => Promise<void>;
  } = $props();

  let open = $state(false);
  let withCreds = $state(false);
  let recent = $state<Array<{ id: number; url: string; filename: string }>>([]);

  const arm = (item: AttentionSummary) =>
    act(async () => {
      const res = await ask<{ referrerError?: string }>({
        type: "arm_refresh",
        id: item.id,
        filename: item.filename,
        host: item.host,
        ...(item.referrer ? { referrer: item.referrer } : {}),
        withCreds,
      });
      const downloads = await ask<typeof recent>({ type: "get_recent_browser_downloads" });
      if (Array.isArray(downloads)) recent = downloads;
      return (
        res?.referrerError ??
        `Start ${item.filename} again in the browser within 5 minutes, or choose it from the list.`
      );
    }, "Could not prepare the new link.");

  const pick = (downloadId: number) =>
    act(async () => {
      const res = await ask<{ message?: string; browserCopyKept?: boolean }>({
        type: "pick_refresh_download",
        downloadId,
      });
      const message = res?.message ?? "The link is renewed.";
      return res?.browserCopyKept ? `${message} The browser keeps its download.` : message;
    }, "The link was not renewed. The browser keeps its download.");
</script>

<section>
  <button type="button" class="toggle" aria-expanded={open} onclick={() => (open = !open)}>
    <Icon name="alert" size={16} />
    <span>Needs attention</span>
    <span class="num">{count}</span>
    <Icon name={open ? "chevron-up" : "chevron-down"} size={16} />
  </button>
  {#if open}
    <ul>
      {#each items as item (item.id)}
        <li>
          <div class="about">
            <span class="ellipsis" title={item.filename}>{item.filename}</span>
            <span class="hint ellipsis">Link expired · {item.host} · {formatAge(item.age_secs)} ago</span>
          </div>
          <button type="button" class="btn small" disabled={busy} onclick={() => void arm(item)}>New link</button>
        </li>
      {/each}
    </ul>
    <label class="check"><input type="checkbox" bind:checked={withCreds} /> Include login cookies</label>
    {#if recent.length > 0}
      <p class="hint">Downloads of the browser:</p>
      <ul>
        {#each recent as dl (dl.id)}
          <li>
            <button type="button" class="btn small match" disabled={busy} onclick={() => void pick(dl.id)}>
              <span class="ellipsis">{dl.filename || dl.url}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>

<style>
  .toggle {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    min-height: 32px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: var(--status-warning-bg);
    color: var(--status-warning);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    cursor: pointer;
  }
  .num {
    margin-left: auto;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 42px;
    font-size: var(--fs-sm);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    font-weight: var(--fw-medium);
    line-height: 16px;
  }
  .match {
    flex: 1;
    justify-content: flex-start;
    min-width: 0;
  }
</style>
