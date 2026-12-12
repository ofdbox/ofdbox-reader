import { writable } from 'svelte/store';

/**
 * How the reader draws native tiles.
 *
 * `img` points an `<img>` at the tile URL, which lets the WebView's image pipeline do the
 * decoding; `canvas` fetches the PNG and keeps the bitmap in the reader's own map, so the memory
 * is released the moment the document changes. Both run against the same tile cache, and the
 * shell serves the responses without a cache header, so neither leaves tiles on disk.
 */
export type TileMode = 'img' | 'canvas';

const KEY = 'ofdbox.tileMode';

function load(): TileMode {
  try {
    return window.localStorage.getItem(KEY) === 'canvas' ? 'canvas' : 'img';
  } catch {
    // Private mode or a blocked storage: the default is fine.
    return 'img';
  }
}

export const tileMode = writable<TileMode>(load());

export function setTileMode(mode: TileMode): void {
  try {
    window.localStorage.setItem(KEY, mode);
  } catch {
    // Remembering the choice is a convenience; the switch still applies for this session.
  }
  tileMode.set(mode);
}
