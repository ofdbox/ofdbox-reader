/**
 * Native engine port: the Tauri shell serves metadata through commands and pixels through the
 * `ofdbox://` protocol, so no document bytes and no tile buffers cross the JS bridge.
 *
 * Only loaded inside the Tauri WebView (see `lib/engine-select.ts`); the browser build never
 * imports it.
 */

import { invoke } from '@tauri-apps/api/core';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PortError } from '../lib/port';
import { uiLog } from '../lib/ui-log';
import type {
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
        return new PortError(record.message ?? '打开失败', record.code);
      case 'io':
        return new PortError(record.message ?? '无法读取文件', 'format');
      default:
        if (typeof record.message === 'string') return new PortError(record.message, 'engine');
    }
  }
  return new PortError(typeof error === 'string' ? error : '引擎错误', 'engine');
}

/**
 * Native file dialog; returns the picked path or null.
 *
 * The Android activity result can be lost on the very first invocation after a cold start,
 * which leaves the promise pending forever and the home screen looking unresponsive. The
 * timeout turns that into a visible failure instead of a silent one.
 */
export async function pickNativeDocument(): Promise<string | null> {
  uiLog('pick: opening the document picker');
  let selected: unknown;
  try {
    selected = await Promise.race([
      openDialog({
        multiple: false,
        directory: false,
        filters: [
          { name: '文档', extensions: ['ofd', 'pdf', 'docx', 'md', 'markdown'] },
          { name: '全部文件', extensions: ['*'] }
        ]
      }),
      new Promise((_, reject) =>
        setTimeout(() => reject(new Error('picker-timeout')), 120_000)
      )
    ]);
  } catch (error) {
    uiLog(`pick: dialog failed: ${String(error)}`);
    throw error;
  }
  const path = Array.isArray(selected) ? selected[0] : selected;
  uiLog(`pick: selected ${typeof path === 'string' ? path : String(path)}`);
  return typeof path === 'string' && path.length > 0 ? path : null;
}

export async function createNativePort(): Promise<ReaderPort> {
  const base = await invoke<string>('protocol_base');
  let generation = 0;
  let outline: OutlineItem[] = [];

  async function fetchBitmap(url: string): Promise<ImageBitmap> {
    const response = await fetch(url);
    if (response.status === 204) throw new PortError('stale tile', 'engine');
    if (!response.ok) throw new PortError(`像素请求失败 (${response.status})`, 'engine');
    return createImageBitmap(await response.blob());
  }

  /** Raw RGBA: the shell copies the cached tile out and the WebView wraps it in an ImageData,
   *  which is about twice as fast as encoding and decoding PNG for every tile. */
  async function fetchTile(key: TileKey): Promise<ImageBitmap> {
    const url = `${base}/tile/${key.page}/${key.dpi}/${key.col}/${key.row}.png?g=${generation}&fmt=rgba`;
    const response = await fetch(url);
    if (response.status === 204) throw new PortError('stale tile', 'engine');
    if (!response.ok) throw new PortError(`像素请求失败 (${response.status})`, 'engine');
    const width = Number(response.headers.get('x-tile-width'));
    const height = Number(response.headers.get('x-tile-height'));
    const buffer = await response.arrayBuffer();
    if (!width || !height || buffer.byteLength !== width * height * 4) {
      // Older shells answer PNG for every request; decode that instead of failing.
      return fetchBitmap(
        `${base}/tile/${key.page}/${key.dpi}/${key.col}/${key.row}.png?g=${generation}`
      );
    }
    const image = new ImageData(new Uint8ClampedArray(buffer), width, height);
    return createImageBitmap(image);
  }

  async function openPath(path: string, password?: string): Promise<DocInfo> {
    let info: RawDocInfo;
    try {
      info = await invoke<RawDocInfo>('open_document', { path, password });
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
      throw new PortError('原生壳不支持从字节打开，请使用文件选择器', 'unsupported');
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
