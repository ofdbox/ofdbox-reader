<script lang="ts">
  import { onMount } from 'svelte';
  import HomeScreen from './screens/HomeScreen.svelte';
  import ReaderScreen from './screens/ReaderScreen.svelte';
  import { app } from './lib/state.svelte';
  import type { ReaderPort } from './lib/port';

  interface Props {
    /** Engine for this session: mock Canvas 2D or the wasm port (see lib/engine-select.ts). */
    port: ReaderPort;
  }

  const { port }: Props = $props();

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
