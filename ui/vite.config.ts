import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// The web build and the Tauri build share this one config: `base: './'` keeps the
// bundle relocatable for the Tauri asset protocol and for any static host.
export default defineConfig({
  base: './',
  plugins: [svelte()],
  server: { port: 1420, strictPort: true },
  build: { target: 'es2022', assetsInlineLimit: 0 }
});
