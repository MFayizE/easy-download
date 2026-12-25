<script lang="ts">
  import { api, ApiError } from "./api";
  import { formatBytes } from "./format";
  import type { DownloadPeers } from "./types";

  let { id }: { id: string } = $props();

  let peers = $state.raw<DownloadPeers | null>(null);
  let error = $state<string | null>(null);

  let sources = $derived([
    ...(peers?.webseeds ?? []).map((w) => ({ ...w, name: w.host, kind: "Web server" })),
    ...(peers?.peers ?? []).map((p) => ({ ...p, name: p.addr, kind: "Peer" })),
  ]);

  // Polls while it is shown; another download starts it again.
  $effect(() => {
    const current = id;
    let cancelled = false;
    peers = null;
    error = null;
    const tick = async () => {
      try {
        const next = await api.peers(current);
        if (cancelled) return;
        peers = next;
        error = null;
      } catch (err) {
        if (cancelled) return;
        error =
          err instanceof ApiError && err.status === 403
            ? "Your key's scope does not allow this view."
            : "Peers are unavailable right now.";
      }
    };
    void tick();
    const timer = setInterval(() => void tick(), 2000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  });
</script>

{#if error}
  <p class="hint">{error}</p>
{:else if peers === null}
  <p class="hint">Loading peers…</p>
{:else if !peers.is_torrent}
  <p class="hint">Peers are only shown for BitTorrent downloads.</p>
{:else}
  <p class="hint">
    {peers.peer_count} peers · {formatBytes(peers.bytes_from_peers)} from peers ·
    {formatBytes(peers.bytes_from_webseeds)} from web servers
  </p>
  {#if peers.peers_redacted}
    <p class="hint">Peer addresses are only visible to local clients of the daemon.</p>
  {/if}
  {#if sources.length > 0}
    <table aria-label="Peers">
      <thead>
        <tr><th>Address</th><th>Kind</th><th class="num">Received</th></tr>
      </thead>
      <tbody>
        {#each sources as source (source.kind + source.name)}
          <tr>
            <td class="mono">{source.name}</td>
            <td>{source.kind}{source.evicted ? " (dropped)" : ""}</td>
            <td class="num">{formatBytes(source.bytes_downloaded)}</td>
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
  td:first-child {
    overflow-wrap: anywhere;
  }
  .num {
    text-align: right;
  }
</style>
