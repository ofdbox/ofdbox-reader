/**
 * Native engine port: the Tauri shell serves metadata through commands and pixels through the
 * `ofdbox://` protocol, so no document bytes and no tile buffers cross the JS bridge.
 *
 * Only loaded inside the Tauri WebView (see `lib/engine-select.ts`); the browser build never
 * imports it.
 */

import { invoke } from '@tauri-apps/api/core';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { PortError } from '../lib/port';
import { strings } from '../lib/strings';
import { uiLog } from '../lib/ui-log';
import type {
  AttachmentInfo,
  DocInfo,
  OutlineItem,
  ReaderPort,
  RenderOptionsInput,
  RenderOptionsState,
  SearchHit,
  SelectionResult,
  TextPosition,
  TileKey
} from '../lib/port';

interface RawDocInfo {
  path?: string;
  name: string;
  pageCount: number;
  pageSizesMm: [number, number][];
  hasMissingFonts: boolean;
  outline: OutlineItem[];
}

interface RawHit {
  page: number;
  count: number;
  rectsMm: [number, number, number, number][];
}

interface RawError {
  code?: string;
  message?: string;
}

function toPortError(error: unknown): PortError {
  if (error && typeof error === 'object') {
    const record = error as RawError;
    switch (record.code) {
      case 'password':
      case 'password-invalid':
      case 'format':
      case 'engine':
        return new PortError(record.message ?? strings.openFailed, record.code);
      case 'io':
        return new PortError(record.message ?? strings.readFileFailed, 'format');
      default:
        if (typeof record.message === 'string') return new PortError(record.message, 'engine');
    }
  }
  return new PortError(typeof error === 'string' ? error : strings.engineError, 'engine');
}

/** Marker for a picker whose activity result never came back. */
class LostPickerResult extends Error {}

/**
 * One picker invocation: resolves the path, null when the user cancelled.
 *
 * The activity result is occasionally dropped on Android (a cold start seems to make it
 * more likely), leaving the plugin promise pending forever. That case is turned into a
 * `LostPickerResult` so the caller can try once more; a cancel is a normal null.
 */
async function pickOnce(): Promise<string | null> {
  // The picker runs in its own activity, so the WebView is hidden while it is up. Coming
  // back without a result means the result was dropped.
  let leftApp = false;
  let lostTimer: ReturnType<typeof setTimeout> | undefined;
  let abandon: ((reason: Error) => void) | undefined;
  const lost = new Promise<never>((_, reject) => {
    abandon = reject;
  });
  const onVisibility = () => {
    if (document.visibilityState !== 'visible') {
      leftApp = true;
      return;
    }
    if (!leftApp || lostTimer) return;
    lostTimer = setTimeout(() => {
      uiLog('pick: came back without a result');
      abandon?.(new LostPickerResult(strings.pickerNoResult));
    }, 2000);
  };
  document.addEventListener('visibilitychange', onVisibility);

  let selected: unknown;
  try {
    selected = await Promise.race([
      openDialog({
        multiple: false,
        directory: false,
        // Desktop dialogs need real extension patterns: an invalid pattern such as `*/*`
        // makes the Windows picker match no files at all. Android instead derives MIME
        // types from extensions, and only `*/*` keeps OFD (which has no MIME type) visible.
        filters: /Android/i.test(navigator.userAgent)
          ? [{ name: strings.allFilesFilter, extensions: ['*/*'] }]
          : [
              { name: strings.documentsFilter, extensions: ['ofd', 'pdf', 'docx', 'pptx', 'md', 'markdown'] },
              { name: strings.allFilesFilter, extensions: ['*'] }
            ],
      }),
      lost,
      new Promise<never>((_, reject) =>
        setTimeout(() => reject(new Error(strings.pickerNoResponse)), 120_000)
      )
    ]);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (/cancel/i.test(message)) {
      uiLog('pick: cancelled');
      return null;
    }
    throw error;
  } finally {
    document.removeEventListener('visibilitychange', onVisibility);
    if (lostTimer) clearTimeout(lostTimer);
  }

  const path = Array.isArray(selected) ? selected[0] : selected;
  uiLog(`pick: selected ${typeof path === 'string' ? path : String(path)}`);
  return typeof path === 'string' && path.length > 0 ? path : null;
}

/**
 * Native file dialog; returns the picked path or null.
 *
 * A dropped activity result is retried once, because the failure is intermittent and the
 * retry is what makes the second attempt work for the user anyway.
 */
export async function pickNativeDocument(): Promise<string | null> {
  uiLog('pick: opening the document picker');
  try {
    const first = await pickOnce();
    if (first) return first;
    return null;
  } catch (error) {
    if (error instanceof LostPickerResult) {
      uiLog('pick: retrying once after a lost result');
      const second = await pickOnce();
      if (second) return second;
      throw new Error(strings.pickerNoResultRetry);
    }
    uiLog(`pick: dialog failed: ${String(error)}`);
    throw error;
  }
}
export async function createNativePort(): Promise<ReaderPort> {
  /** Rejects if a shell request does not answer in time, so its slot is not held forever. */
  function withDeadline<T>(work: Promise<T>, ms = 12_000): Promise<T> {
    return Promise.race([
      work,
      new Promise<T>((_, reject) =>
        setTimeout(() => reject(new PortError(strings.tileRequestTimeout, 'engine')), ms)
      )
    ]);
  }

  // The first IPC call can race the WebView bridge during startup. Fail fast instead of
  // leaving the boot overlay on screen forever; main.ts reloads once on a boot failure.
  const base = await withDeadline(invoke<string>('protocol_base'), 5_000);
  let generation = 0;
  let outline: OutlineItem[] = [];

  async function fetchBitmap(url: string): Promise<ImageBitmap> {
    // A request the shell never answers (cancelled by the WebView, or a stuck render) would
    // otherwise hold its concurrency slot forever and stop every later tile.
    // Racing a deadline instead of aborting: the WebView does not cancel a custom-scheme
    // request, so `abort()` alone would leave the caller waiting forever.
    return await withDeadline(
      (async () => {
        const response = await fetch(url);
        if (response.status === 204) throw new PortError('stale tile', 'engine');
        if (!response.ok) throw new PortError(strings.tileRequestFailed(response.status), 'engine');
        return await createImageBitmap(await response.blob());
      })()
    );
  }

  /** Raw RGBA, used when the WebView cannot decode a PNG blob. Costs 1 MB per tile. */
  /** Raw RGBA, used when the WebView cannot decode a PNG blob. Costs 1 MB per tile. */
  async function fetchTileRaw(key: TileKey): Promise<ImageBitmap> {
    const url = `${base}/tile/${key.page}/${key.dpi}/${key.col}/${key.row}.png?g=${generation}&fmt=rgba`;
    return await withDeadline(
      (async () => {
        const response = await fetch(url);
        if (response.status === 204) throw new PortError('stale tile', 'engine');
        if (!response.ok) throw new PortError(strings.tileRequestFailed(response.status), 'engine');
        const width = Number(response.headers.get('x-tile-width'));
        const height = Number(response.headers.get('x-tile-height'));
        const buffer = await response.arrayBuffer();
        if (!width || !height || buffer.byteLength !== width * height * 4) {
          throw new PortError(strings.tileDataIncomplete, 'engine');
        }
        return await createImageBitmap(new ImageData(new Uint8ClampedArray(buffer), width, height));
      })()
    );
  }

  let pngTilesFailed = false;

  /**
   * PNG tiles: the shell hands each response to the WebView through a Java byte array on a
   * 256 MB heap, so a 1 MB raw RGBA tile per request runs the app out of memory. A text tile
   * as PNG is a few tens of kilobytes.
   *
   * If this WebView cannot decode the blob (some vendors' WebView builds fail on large PNGs),
   * fall back to raw RGBA instead of leaving the tile missing forever.
   */
  async function fetchTile(key: TileKey): Promise<ImageBitmap> {
    if (pngTilesFailed) return fetchTileRaw(key);
    try {
      return await fetchBitmap(
        `${base}/tile/${key.page}/${key.dpi}/${key.col}/${key.row}.png?g=${generation}`
      );
    } catch (error) {
      if (error instanceof PortError && error.message.includes('stale')) throw error;
      pngTilesFailed = true;
      return fetchTileRaw(key);
    }
  }

  async function openPath(path: string, password?: string, persisted = false): Promise<DocInfo> {
    let info: RawDocInfo;
    try {
      info = await invoke<RawDocInfo>('open_document', { path, password, persisted });
    } catch (error) {
      throw toPortError(error);
    }
    generation = await invoke<number>('engine_generation');
    outline = info.outline ?? [];
    return {
      name: info.name,
      path: info.path,
      pageCount: info.pageCount,
      pageSizesMm: info.pageSizesMm,
      hasMissingFonts: info.hasMissingFonts,
      encrypted: false,
      outline
    };
  }

  return {
    kind: 'native',
    openPath,

    async clearOpenedCache() {
      await invoke('clear_opened_cache');
    },

    async open() {
      // The shell opens by path; `open` only exists so the port satisfies the interface.
      throw new PortError(strings.openFromBytesUnsupported, 'unsupported');
    },

    async refreshGeneration() {
      generation = await invoke<number>('engine_generation');
    },

    /** Missing-font names collected while the pages were built. */
    async missingFonts(): Promise<string[]> {
      return invoke<string[]>('missing_fonts');
    },

    tileUrl(key: TileKey) {
      return `${base}/tile/${key.page}/${key.dpi}/${key.col}/${key.row}.png?g=${generation}`;
    },

    async tile(key: TileKey) {
      try {
        return await fetchTile(key);
      } catch (error) {
        // A 204 means the shell rebuilt the document after this generation was captured
        // (render options, reload). Refresh the generation and ask once more instead of
        // leaving the tile blank.
        if (error instanceof PortError && error.code === 'engine' && error.message.includes('stale')) {
          generation = await invoke<number>('engine_generation');
          return fetchTile(key);
        }
        throw error;
      }
    },

    async thumbnail({ page, widthPx }) {
      const width = Math.max(16, Math.round(widthPx));
      return fetchBitmap(`${base}/thumb/${page}.png?w=${width}`);
    },

    async search(query: string): Promise<SearchHit[]> {
      try {
        const hits = await invoke<RawHit[]>('search', { query });
        return hits.map((hit) => ({
          page: hit.page,
          count: hit.count,
          snippet: '',
          rectsMm: hit.rectsMm
        }));
      } catch (error) {
        throw toPortError(error);
      }
    },

    async outline() {
      return outline;
    },

    async attachments(): Promise<AttachmentInfo[]> {
      try {
        return await invoke<AttachmentInfo[]>('attachments');
      } catch (error) {
        throw toPortError(error);
      }
    },

    async saveAttachment(id: number, name: string): Promise<boolean> {
      const filename =
        name.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || 'attachment.bin';
      let path: string | null;
      try {
        path = await saveDialog({ defaultPath: filename });
      } catch (error) {
        throw toPortError(error);
      }
      if (!path) return false;
      try {
        await invoke('save_attachment', { id, path });
        return true;
      } catch (error) {
        throw toPortError(error);
      }
    },

    /** Compaction applies immediately; the backend is picked up by the next document. */
    async setRenderOptions(options: RenderOptionsInput): Promise<RenderOptionsState> {
      try {
        await invoke<number>('set_render_options', {
          compact: options.compact,
          backend: options.backend
        });
      } catch (error) {
        throw toPortError(error);
      }
      generation = await invoke<number>('engine_generation');
      return { compact: options.compact, backend: options.backend };
    },

    async renderOptions(): Promise<RenderOptionsState> {
      const info = await invoke<{ compact: RenderOptionsState['compact']; backend: RenderOptionsState['backend'] }>(
        'render_options'
      );
      return { compact: info.compact, backend: info.backend };
    },

    async hitTest(page: number, xMm: number, yMm: number) {
      try {
        return await invoke<TextPosition | null>('hit_test', { page, x: xMm, y: yMm });
      } catch (error) {
        throw toPortError(error);
      }
    },

    async selection(anchor: TextPosition, focus: TextPosition) {
      try {
        return await invoke<SelectionResult>('selection', { anchor, focus });
      } catch (error) {
        throw toPortError(error);
      }
    },

    async cancelSearch() {
      try {
        await invoke('cancel_search');
      } catch {
        /* nothing to cancel */
      }
    },

    async searchStream(
      query: string,
      onBatch: (hits: SearchHit[], page: number, pageCount: number) => void
    ) {
      const { Channel } = await import('@tauri-apps/api/core');
      const channel = new Channel<{ page: number; pageCount: number; hits: RawHit[] }>();
      channel.onmessage = (batch) => {
        onBatch(
          batch.hits.map((hit) => ({
            page: hit.page,
            count: hit.count,
            snippet: '',
            rectsMm: hit.rectsMm
          })),
          batch.page,
          batch.pageCount
        );
      };
      try {
        await invoke('search_stream', { query, channel });
      } catch (error) {
        throw toPortError(error);
      }
    },

    async close() {
      await invoke('close_document');
    }
  };
}
