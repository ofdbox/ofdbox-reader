<script lang="ts">
  import { onMount } from 'svelte';
  import HomeScreen from './screens/HomeScreen.svelte';
  import ReaderScreen from './screens/ReaderScreen.svelte';
  import { app } from './lib/state.svelte';
  import { MockPort } from './lib/mock-port';
  import type { ReaderPort } from './lib/port';

  // One line to switch engines: the wasm port (phase 1) and the Tauri port
  // (phase 3) implement the same `ReaderPort`.
  const port: ReaderPort = new MockPort();

  onMount(() => {
    document.documentElement.dataset.theme = app.theme;
  });
</script>

<div class="app-shell">
  {#if app.screen === 'home'}
    <HomeScreen {port} />
  {:else}
    <ReaderScreen {port} />
  {/if}

  {#if app.toast}
    <div class="toast">{app.toast}</div>
  {/if}
</div>
