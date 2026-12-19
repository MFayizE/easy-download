<script lang="ts">
  let { title = "EASY DOWNLOAD" }: { title?: string } = $props();
</script>

<main>
  <h1>{title}</h1>
  <p data-testid="status">Desktop shell scaffold (Milestone 2.1)</p>
</main>

<style>
  main {
    padding: 16px;
  }
  h1 {
    font-size: 15px;
    font-weight: 600;
    margin: 0 0 8px;
  }
</style>
