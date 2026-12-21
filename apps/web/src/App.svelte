<script lang="ts">
  import Login from "./lib/Login.svelte";
  import Workspace from "./lib/Workspace.svelte";
  import { api } from "./lib/api";
  import type { Scope } from "./lib/types";

  let scope = $state<Scope | null>(null);
  let banner = $state<string | null>(null);

  function signedIn(s: Scope) {
    banner = null;
    scope = s;
  }

  function signedOut(reason: string | null) {
    api.clearSession();
    scope = null;
    banner = reason;
  }
</script>

{#if scope === null}
  <Login onSignedIn={signedIn} {banner} />
{:else}
  <Workspace {scope} onSignedOut={signedOut} />
{/if}
