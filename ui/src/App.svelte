<script lang="ts">
  import { onMount } from 'svelte';
  import HomeScreen from './screens/HomeScreen.svelte';
  import ReaderScreen from './screens/ReaderScreen.svelte';
  import { app, reader, setTheme } from './lib/state.svelte';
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

  /** Desktop layout from 900px; the same components serve both shells. */
  let wide = $state(false);

  onMount(() => {
    document.documentElement.dataset.theme = app.theme;
    const query = window.matchMedia('(min-width: 900px)');
    wide = query.matches;
    const onChange = (event: MediaQueryListEvent) => {
      wide = event.matches;
    };
    query.addEventListener('change', onChange);

    // Visual smoke tests open a mock document directly: `?screen=reader`.
    const params = new URLSearchParams(location.search);
    if (params.get('spread') === '1') reader.spread = true;
    if (params.get('sheet') === 'settings') app.sheet = 'settings';
    if (params.get('theme') === 'dark' || params.get('theme') === 'light') {
      setTheme(params.get('theme') as 'dark' | 'light');
      document.documentElement.dataset.theme = app.theme;
    }
    if (params.get('screen') === 'reader' && app.screen === 'home') {
      void port
        .open({ name: '预览文档.ofd', bytes: new ArrayBuffer(1) })
        .then((info) => {
          reader.doc = info;
          reader.page = 0;
          app.screen = 'reader';
        })
        .catch(() => {
          /* the mock engine always succeeds; a real engine may need a file */
        });
    }

    // The Android activity asks the page whether it wants the back gesture: a sheet closes
    // first, then the reader returns home, and only the home screen lets the app exit.
    (window as unknown as { __ofdboxBack?: () => boolean }).__ofdboxBack = () => {
      if (app.sheet) {
        app.sheet = null;
        return true;
      }
      if (app.screen === 'reader') {
        app.screen = 'home';
        return true;
      }
      return false;
    };

    // Another app can hand over a document at any time ("Open with"), including while the
    // reader is on screen, so the shell is polled instead of relying on a resume event.
    let polling = false;
    const poll = async () => {
      if (!embedded || polling || document.visibilityState !== 'visible') return;
      polling = true;
      try {
        const { invoke } = await import('@tauri-apps/api/core');
        const path = await invoke<string | null>('take_pending_open');
        if (path) {
          app.pendingOpen = path;
          app.screen = 'home';
        }
      } catch {
        // Not a native shell: nothing to poll.
      } finally {
        polling = false;
      }
    };
    void poll();
    const timer = setInterval(poll, 2000);
    const onVisible = () => void poll();
    document.addEventListener('visibilitychange', onVisible);

    return () => {
      query.removeEventListener('change', onChange);
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  });
</script>

<div class="app-shell" data-embedded={embedded} data-layout={wide ? 'desktop' : 'mobile'}>
  {#if app.screen === 'home'}
    <HomeScreen {port} {wide} />
  {:else}
    <ReaderScreen {port} shell={wide ? 'desktop' : 'mobile'} />
  {/if}

  {#if app.toast}
    <div class="toast">{app.toast}</div>
  {/if}
</div>
