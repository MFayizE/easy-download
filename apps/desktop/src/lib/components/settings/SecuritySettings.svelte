<script lang="ts">
  import { anchor } from "../../settingsIndex";
  import SigningKeysTab from "../SigningKeysTab.svelte";
  import CredentialVault from "./CredentialVault.svelte";
  import HostKeyForm from "./HostKeyForm.svelte";
  import ReceiptCheck from "./ReceiptCheck.svelte";
  import ScanSettings from "./ScanSettings.svelte";
</script>

<section class="panel" id={anchor("keys")}>
  <h3>Signing keys of publishers</h3>
  <SigningKeysTab />
</section>

<section class="panel" id={anchor("receipt")}>
  <h3>Verify a receipt</h3>
  <p class="hint">
    A receipt shows that a file has not changed since this installation downloaded it. It does not
    prove to others where the file came from.
  </p>
  <ReceiptCheck />
</section>

<section class="panel" id={anchor("credentials")}>
  <h3>Credential vault</h3>
  <CredentialVault />
</section>

<section class="panel" id={anchor("scan")}>
  <h3>Virus checks</h3>
  <ScanSettings />
</section>

<section class="panel">
  <details class="advanced" id={anchor("host-keys")}>
    <summary>Advanced: approve the key of an SFTP server</summary>
    <HostKeyForm />
  </details>
</section>
