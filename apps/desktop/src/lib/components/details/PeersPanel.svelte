<script lang="ts">
  import { formatBytes } from "../../format";
  import type { DownloadPeersView } from "../../types";

  /** Where a torrent gets its data from. It asks again while it is on screen. */
  let {
    id,
    load,
  }: { id: string; load: (id: string) => Promise<DownloadPeersView> } = $props();

  const POLL_MS = 2000;
  let view = $state.raw<DownloadPeersView | null>(null);
  let failed = $state(false);

  $effect(() => {
    const current = id;
    const fetchFor = load;
    let stopped = false;
    const tick = async () => {
      try {
        const next = await fetchFor(current);
        if (stopped) return;
        view = next;
        failed = false;
      } catch {
        if (!stopped) failed = true;
      }
    };
    void tick();
    const timer = setInterval(() => void tick(), POLL_MS);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  });

  const sources = $derived(
    view?.id === id
      ? [
          ...view.webseeds.map((w) => ({ ...w, name: w.host, kind: "Web server", bytesUploaded: 0 })),
          ...view.peers.map((p) => ({
            ...p,
            name: p.addr,
            kind: p.connected || p.evicted ? "Peer" : "Peer (left)",
          })),
        ]
      : null,
  );
</script>

{#if failed}
  <p class="hint">Peers are unavailable right now.</p>
{:else if !view || !sources}
  <p class="hint">Loading peers…</p>
{:else}
  <p class="hint">
    {view.peers.filter((p) => p.connected).length} of {view.peerCount} peers connected ·
    {formatBytes(view.bytesFromPeers)} from peers ·
    {formatBytes(view.bytesFromWebseeds)} from web servers
  </p>
  {#if sources.length > 0}
    <table aria-label="Peers">
      <thead>
        <tr><th>Address</th><th>Kind</th><th class="num">Received</th><th class="num">Sent</th></tr>
      </thead>
      <tbody>
        {#each sources as source (source.kind + source.name)}
          <tr>
            <td class="mono">{source.name}</td>
            <td>{source.kind}{source.evicted ? " (dropped)" : ""}</td>
            <td class="num">{formatBytes(source.bytesDownloaded)}</td>
            <td class="num">{formatBytes(source.bytesUploaded)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
{/if}

<style>
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-xs);
  }
  th {
    color: var(--text-muted);
    font-weight: var(--fw-semibold);
    text-align: left;
  }
  th,
  td {
    height: 26px;
    padding: 0 var(--sp-2) 0 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .num {
    text-align: right;
  }
</style>
