<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { api } from "./lib/ipc";
  import { applyTheme } from "./lib/theme";
  import type { BasketItemView } from "./lib/types";
  import DropBasket from "./lib/components/DropBasket.svelte";

  let items = $state<BasketItemView[]>([]);
  let globalBps = $state(0);
  let isWayland = $state(false);
  let unlisteners: (() => void)[] = [];

  async function refresh() {
    try {
      const snap = await api.getBasketRecent();
      items = snap.items;
      globalBps = snap.globalBps;
      isWayland = snap.isWayland;
      applyTheme(snap.theme);
    } catch {
      // Daemon temporarily unavailable.
    }
  }

  onMount(async () => {
    // Before the first reading, so that no change is lost in between.
    unlisteners = await Promise.all([
      api.onProgress((p) => {
        globalBps = p.globalBps;
      }),
      api.onDownloadEvent(() => {
        void refresh();
      }),
      api.onThemeChanged(applyTheme),
    ]).catch(() => [] as (() => void)[]);
    await refresh();
  });

  onDestroy(() => {
    for (const u of unlisteners) u();
  });
</script>

<DropBasket
  {items}
  {globalBps}
  {isWayland}
  onAddUrl={async (url) => {
    await api.addUrl({ url });
    await refresh();
  }}
  onClose={() => {
    void api.closeDropBasket();
  }}
/>
