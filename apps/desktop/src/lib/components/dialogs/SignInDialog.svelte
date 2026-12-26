<script lang="ts">
  import { untrack } from "svelte";
  import { messageOf } from "../../errors";
  import { api } from "../../ipc";
  import { loginSite } from "../../rowState";
  import type { DownloadRow } from "../../types";
  import Dialog from "../Dialog.svelte";
  import PasswordInput from "../PasswordInput.svelte";

  let {
    rows,
    onSignedIn,
    onClose,
  }: { rows: DownloadRow[]; onSignedIn: (ids: string[]) => void; onClose: () => void } = $props();

  const uid = $props.id();
  const site = untrack(() => (rows[0] && loginSite(rows[0])) ?? "");
  let name = $state("");
  let password = $state("");
  let error = $state<string | null>(null);

  async function submit() {
    error = null;
    // The login is sent as "name:password".
    if (name.includes(":")) {
      error = "A name cannot have a colon.";
      return;
    }
    const secret = `${name}:${password}`;
    // Not kept after a failure either.
    password = "";
    try {
      await api.vaultSetSecret({ kind: "site_login", label: site, secret });
      onSignedIn(rows.filter((row) => loginSite(row) === site).map(({ id }) => id));
      onClose();
    } catch (err) {
      error = messageOf(err, "The login could not be saved.");
    }
  }
</script>

<Dialog title="Sign in" subtitle={site} width={420} {onClose} onSubmit={() => void submit()}>
  <label class="field">
    <span>Name</span>
    <input
      type="text"
      required
      data-autofocus
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      bind:value={name}
    />
  </label>
  <div class="field">
    <label for={`${uid}-password`}>Password</label>
    <PasswordInput id={`${uid}-password`} bind:value={password} />
  </div>
  <p class="hint">
    Kept in the credential store of the system and sent to this site only. You can remove it in the
    settings under “Security”.
  </p>
  {#if /^(http|ftp):/.test(site)}
    <p class="message warn">This site has no encryption. Others in the network can read the login.</p>
  {/if}
  {#if error}<p class="message err" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <button type="button" class="btn" onclick={onClose}>Cancel</button>
    <button type="submit" class="btn primary">Sign in</button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
