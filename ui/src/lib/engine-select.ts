/**
 * Engine selection.
 *
 * Inside the Tauri shell the native port is the default; `?engine=wasm` boots the wasm engine
 * (useful for comparisons in the same WebView) and anything else keeps the Canvas 2D mock, so
 * the UI can be developed without any engine artifact.
 */

import { MockPort } from './mock-port';
import type { ReaderPort } from './port';

export type EngineKind = 'mock' | 'wasm' | 'native';

export function isTauri(): boolean {
  if (typeof window === 'undefined') return false;
  return Boolean((window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__);
}

export function requestedEngine(): EngineKind {
  if (typeof location !== 'undefined') {
    const value = new URLSearchParams(location.search).get('engine');
    if (value === 'wasm' || value === 'native' || value === 'mock') return value;
  }
  // A deployed web build should open real documents, so the browser gets the wasm engine
  // unless it was asked for something else. The mock stays reachable with `?engine=mock`.
  return isTauri() ? 'native' : 'wasm';
}

/** Create the port for this page; awaited before the app mounts. */
export async function createPort(): Promise<ReaderPort> {
  switch (requestedEngine()) {
    case 'wasm': {
      try {
        const { createWasmPort } = await import('../engine/wasm-port');
        return await createWasmPort();
      } catch (error) {
        // The wasm bundle is built separately; without it the UI still has to render.
        console.warn('wasm engine unavailable, falling back to the mock engine', error);
        return new MockPort();
      }
    }
    case 'native': {
      const { createNativePort } = await import('../engine/native-port');
      return createNativePort();
    }
    default:
      return new MockPort();
  }
}
