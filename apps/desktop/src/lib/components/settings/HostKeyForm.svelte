<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let host = $state("");
  let port = $state(22);
  let key = $state("");
  const task = new Task();

  function onsubmit(e: SubmitEvent) {
    e.preventDefault();
    void task.run("The server key could not be saved.", async () => {
      const pinned = await api.approveSftpHostKey({
        host: host.trim(),
        port,
        keyOpenssh: key.trim(),
      });
      key = "";
      return `Approved ${pinned.host}:${pinned.port} — ${pinned.sha256_fingerprint}`;
    });
  }
</script>

<form class="stack" {onsubmit}>
  <p class="hint">
    Downdeck connects to an SFTP server only if you approved its key here (TOFU, trust on first use).
    A server that later shows another key is refused. The keys are kept in a
    <code>known_hosts</code> file of Downdeck; your own <code>~/.ssh</code> is not touched.
  </p>
  <div class="grid2">
    <label class="field">
      <span>Server</span>
      <input type="text" bind:value={host} required placeholder="files.example.org" />
    </label>
    <label class="field">
      <span>Port</span>
      <input type="number" min="1" max="65535" required bind:value={port} />
    </label>
  </div>
  <label class="field">
    <span>Public key of the server (compare its fingerprint with a source you trust)</span>
    <input type="text" class="mono" bind:value={key} required placeholder="ssh-ed25519 AAAA…" />
  </label>
  <TaskMessage {task} />
  <div class="actions">
    <button type="submit" class="btn primary" disabled={task.busy}>Approve server key</button>
  </div>
</form>
