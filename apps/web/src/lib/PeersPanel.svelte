<script lang="ts">
  import { api, ApiError } from "./api";
  import { formatBytes } from "./format";
  import type { DownloadPeers } from "./types";

  let { id }: { id: string } = $props();

  let peers = $state<DownloadPeers | null>(null);
  let error = $state<string | null>(null);

  // Poll while mounted; a different download id restarts the loop.
  $effect(() => {
    const current = id;
    let cancelled = false;
    peers = null;
    error = null;
    const tick = async () => {
      try {
        const next = await api.peers(current);
        if (!cancelled) {
          peers = next;
          error = null;
        }
      } catch (err) {
        if (!cancelled) error = err instanceof ApiError && err.status === 403 ? "Your key's scope does not allow this view." : "Peers are unavailable right now.";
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

<section aria-label="Peers">
  {#if error}
    <p class="muted">{error}</p>
  {:else if peers === null}
    <p class="muted">Loading peers…</p>
  {:else if !peers.is_torrent}
    <p class="muted">Peers are only shown for BitTorrent downloads.</p>
  {:else}
    <p>
      <strong>{peers.peer_count}</strong> peers · {formatBytes(peers.bytes_from_peers)} from peers ·
      {formatBytes(peers.bytes_from_webseeds)} from web seeds
    </p>
    {#if peers.peers_redacted}
      <p class="muted">Peer addresses are only visible to local clients of the daemon.</p>
    {/if}
    {#if peers.webseeds.length > 0}
      <h3>Web seeds</h3>
      <ul aria-label="Web seeds">
        {#each peers.webseeds as w (w.host)}
          <li class="mono">{w.host} · {formatBytes(w.bytes_downloaded)}{w.evicted ? " · evicted" : ""}</li>
        {/each}
      </ul>
    {/if}
    {#if peers.peers.length > 0}
      <h3>Peers</h3>
      <ul aria-label="Peer addresses">
        {#each peers.peers as p (p.addr)}
          <li class="mono">{p.addr} · {formatBytes(p.bytes_downloaded)}{p.evicted ? " · evicted" : ""}</li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>

<style>
  p,
  h3 {
    margin: 0 0 var(--sp-2);
  }
  h3 {
    font-size: var(--fs-sm);
    color: var(--text-secondary);
  }
  ul {
    margin: 0 0 var(--sp-2);
    padding-left: var(--sp-4);
  }
</style>
