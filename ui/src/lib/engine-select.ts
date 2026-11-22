/**
 * Engine selection.
 *
 * `?engine=wasm` boots the real engine (the wasm port); anything else keeps the Canvas 2D
 * mock, so the UI can be developed and reviewed without the wasm artifact. The Tauri build
 * will add its own native port behind the same switch.
 */

import { MockPort } from './mock-port';
import type { ReaderPort } from './port';

export type EngineKind = 'mock' | 'wasm' | 'native';

export function requestedEngine(): EngineKind {
  if (typeof location === 'undefined') return 'mock';
  const value = new URLSearchParams(location.search).get('engine');
  if (value === 'wasm') return 'wasm';
  return 'mock';
}

/** Create the port for this page; awaited before the app mounts. */
export async function createPort(): Promise<ReaderPort> {
  if (requestedEngine() === 'wasm') {
    const { createWasmPort } = await import('../engine/wasm-port');
    return createWasmPort();
  }
  return new MockPort();
}
