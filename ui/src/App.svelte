<script lang="ts">
  import { onMount } from 'svelte';
  import HomeScreen from './screens/HomeScreen.svelte';
  import ReaderScreen from './screens/ReaderScreen.svelte';
  import { app } from './lib/state.svelte';
  import { isTauri } from './lib/engine-select';
  import type { ReaderPort } from './lib/port';

  interface Props {
    /** Engine for this session: mock Canvas 2D, the wasm port or the native shell port. */
    port: ReaderPort;
  }

  const { port }: Props = $props();

  // Inside the Tauri shell the window already has a phone shape, so the shell must fill it
  // instead of drawing the device frame used by the desktop browser preview.
  const embedded = isTauri();

  onMount(() => {
    document.documentElement.dataset.theme = app.theme;
  });
</script>

<div class="app-shell" data-embedded={embedded}>
  {#if app.screen === 'home'}
    <HomeScreen {port} />
  {:else}
    <ReaderScreen {port} />
  {/if}

  {#if app.toast}
    <div class="toast">{app.toast}</div>
  {/if}
</div>
