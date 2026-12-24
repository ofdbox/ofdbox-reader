import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { createPort } from './lib/engine-select';
import { restoreRenderBackend } from './lib/state.svelte';
import { hideBootOverlay, setBootIdle } from './lib/boot';

const target = document.getElementById('app');
if (!target) throw new Error('#app is missing');

setBootIdle();

// The engine is created before mounting so screens receive a ready port; `?engine=wasm`
// loads the wasm chunk on demand, the default keeps the mock.
const port = await createPort();
await restoreRenderBackend(port);

export default mount(App, { target, props: { port } });

// The app has rendered; the boot overlay from index.html is no longer needed.
hideBootOverlay();
