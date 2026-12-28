import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { createPort } from './lib/engine-select';
import { restoreRenderBackend } from './lib/state.svelte';
import { hideBootOverlay, setBootIdle, showBootError } from './lib/boot';

const target = document.getElementById('app');
if (!target) throw new Error('#app is missing');
const mountTarget: HTMLElement = target;

const BOOT_RETRY_KEY = 'ofdbox:boot-retry';

function reloadOnceOnBootFailure(): void {
  try {
    if (sessionStorage.getItem(BOOT_RETRY_KEY)) return;
    sessionStorage.setItem(BOOT_RETRY_KEY, '1');
    location.reload();
  } catch {
    // Storage can be unavailable; leave the retry button visible.
  }
}

async function boot(): Promise<void> {
  setBootIdle();
  try {
    // The engine is created before mounting so screens receive a ready port; `?engine=wasm`
    // loads the wasm chunk on demand, the default keeps the mock.
    const port = await createPort();
    await restoreRenderBackend(port);
    mount(App, { target: mountTarget, props: { port } });
    // The app has rendered; the boot overlay from index.html is no longer needed.
    hideBootOverlay();
    try {
      sessionStorage.removeItem(BOOT_RETRY_KEY);
    } catch {
      // Storage can be unavailable.
    }
  } catch (error) {
    console.error('[boot] failed to start the reader', error);
    showBootError();
    reloadOnceOnBootFailure();
  }
}

void boot();
