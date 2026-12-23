<script lang="ts">
  import type { Task } from "../../task.svelte";

  let { task }: { task: Task } = $props();
</script>

{#if task.error}<p class="message err" role="alert">{task.error}</p>{/if}
{#if task.notice}<p class="message ok" role="status">{task.notice}</p>{/if}
