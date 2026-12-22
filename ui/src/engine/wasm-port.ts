/**
 * wasm engine port: adapts the wasm-bindgen `Engine` to the shared `ReaderPort`.
 *
 * The crate (`crates/ofdbox-reader-wasm`) is built by `scripts/build-wasm.ps1` into
 * `./pkg`; the generated glue is not committed, so the import is marked as expected-unknown.
 * Tile pixels arrive as raw RGBA and are turned into `ImageBitmap`s here.
 */

import { PortError } from '../lib/port';
import { reportEngineProgress, reportEngineReady } from '../lib/boot';
import { strings } from '../lib/strings';
import type {
  AttachmentInfo,
  DocInfo,
  FontFaceInput,
  OutlineItem,
  ReaderPort,
  RenderOptionsInput,
  RenderOptionsState,
  SearchHit,
  TextPosition,
  TileKey
} from '../lib/port';

interface BitmapPayload {
  width: number;
  height: number;
  data: Uint8Array;
}

interface RawOutline {
  title: string;
  page: number;
  depth: number;
  children: RawOutline[];
}

interface RawHit {
  page: number;
  count: number;
  rects: [number, number, number, number][];
}

/** Text position as the wasm glue returns it. */
interface RawTextPosition {
  page: number;
  item: number;
  charOffset: number;
}

/** Selection payload as the wasm glue returns it. */
interface RawSelection {
  text: string;
  rects: { page: number; rects: [number, number, number, number][] }[];
}

interface RawDocInfo extends DocInfo {
  outline: RawOutline[] | OutlineItem[];
}

/** Attachment metadata as the wasm glue returns it. */
interface RawAttachment {
  id: number;
  name: string;
  format: string | null;
  size: number;
}

/** The wasm-bindgen surface implemented in `crates/ofdbox-reader-wasm`. */
interface WasmEngine {
  open(name: string, bytes: Uint8Array, password?: string): RawDocInfo;
  pageCount(): number;
  generation(): number;
  tile(page: number, dpi: number, col: number, row: number, generation: number): BitmapPayload | undefined;
  tilePng(page: number, dpi: number, col: number, row: number, generation: number): Uint8Array | undefined;
  applyFonts(faces: { name: string; bytes: Uint8Array }[]): {
    generation: number;
    info: RawDocInfo | null;
  };
  /** Names of the fonts that built pages reported as missing. */
  missingFonts(): string[];
  thumbnail(page: number, maxDimension: number): BitmapPayload;
  renderPage(page: number, dpi: number): BitmapPayload;
  outline(): RawOutline[];
  attachments(): RawAttachment[];
  attachmentBytes(id: number): Uint8Array;
  search(query: string): RawHit[];
  setFonts(fonts: { name: string; bytes: Uint8Array }[]): void;
  setCompactLevel(level: string): number;
  backend(): string;
  hitTest(page: number, x: number, y: number): RawTextPosition | null;
  selection(anchor: RawTextPosition, focus: RawTextPosition): RawSelection;
  stats(): unknown;
  close(): void;
}

interface Glue {
  // The web build accepts a URL, bytes or a Response (see the generated glue).
  default: (input?: { module_or_path?: string | URL | Response | Uint8Array }) => Promise<unknown>;
  Engine: new (budgetMb?: number) => WasmEngine;
}

export interface WasmPortOptions {
  /** Tile cache budget in MiB (default 32). */
  budgetMb?: number;
  /** Explicit .wasm URL; defaults to the URL emitted by the glue next to the JS module. */
  moduleOrPath?: string;
}

function toPortError(error: unknown): PortError {
  if (error && typeof error === 'object') {
    const record = error as { code?: string; message?: string };
    if (
      record.code === 'password' ||
      record.code === 'password-invalid' ||
      record.code === 'format' ||
      record.code === 'engine'
    ) {
      return new PortError(record.message ?? strings.openFailed, record.code);
    }
    if (typeof record.message === 'string') return new PortError(record.message, 'engine');
  }
  return new PortError(String(error), 'engine');
}

function toBitmap(payload: BitmapPayload): Promise<ImageBitmap> {  const { data, width, height } = payload;
  const expected = width * height * 4;
  if (data.byteLength !== expected) {
    return Promise.reject(new PortError('tile payload size mismatch', 'engine'));
  }
  // `ImageData` needs an ArrayBuffer-backed view; the wasm payload is copied once here.
  const pixels = new Uint8ClampedArray(expected);
  pixels.set(data.subarray(0, expected));
  return createImageBitmap(new ImageData(pixels, width, height));
}

function filenameOf(name: string): string {
  const base = name.replace(/[\\/]+$/, '').split(/[\\/]/).pop() ?? '';
  return base && base !== '.' && base !== '..' ? base : 'attachment.bin';
}

function flattenOutline(items: RawOutline[] | OutlineItem[], depth = 0, out: OutlineItem[] = []): OutlineItem[] {
  for (const item of items) {
    const hasChildren = 'children' in item && Array.isArray((item as RawOutline).children);
    out.push({ title: item.title, page: item.page, depth: 'depth' in item ? (item as RawOutline).depth || depth : depth });
    if (hasChildren) flattenOutline((item as RawOutline).children, depth + 1, out);
  }
  return out;
}

/** Create the browser port. Await once per worker/page. */
/**
 * Downloads the engine while reporting progress, and answers a `Response` the glue can
 * instantiate. Returns null when the bytes could not be read, so the caller can fall back.
 */
async function fetchEngineWithProgress(): Promise<Response | null> {
  try {
    const url = new URL('./pkg/ofdbox_reader_wasm_bg.wasm', import.meta.url);
    const response = await fetch(url);
    if (!response.ok || !response.body) return null;
    // A gzipped response reports the compressed length in `content-length` while the body
    // yields the decompressed bytes, so a percentage from these two numbers would lie. Fall
    // back to an indeterminate bar in that case.
    const encoding = response.headers.get('content-encoding') ?? 'identity';
    const total = encoding === 'identity'
      ? Number(response.headers.get('content-length')) || 0
      : 0;
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let loaded = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value) continue;
      chunks.push(value);
      loaded += value.length;
      reportEngineProgress(loaded, total);
    }
    const bytes = new Uint8Array(loaded);
    let offset = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, offset);
      offset += chunk.length;
    }
    return new Response(bytes, { headers: { 'content-type': 'application/wasm' } });
  } catch {
    return null;
  }
}
export async function createWasmPort(options: WasmPortOptions = {}): Promise<ReaderPort> {
  // The glue is generated by scripts/build-wasm.ps1; run it before type-checking.
  const glue = (await import('./pkg/ofdbox_reader_wasm.js')) as Glue;
  // Fetch the engine here instead of letting the glue do it, so the boot overlay can show
  // how much of the few megabytes have arrived. Falls back to the glue's own loader when the
  // response cannot be read.
  const engineBinary = options.moduleOrPath
    ? undefined
    : await fetchEngineWithProgress();
  if (engineBinary) reportEngineReady();
  await glue.default(
    options.moduleOrPath
      ? { module_or_path: options.moduleOrPath }
      : engineBinary
        ? { module_or_path: engineBinary }
        : undefined
  );

  const engine = new glue.Engine(options.budgetMb ?? 32);
  let generation = engine.generation();

  /** One shape for the document metadata, whether it came from `open` or a re-layout. */
  function normalizeInfo(info: RawDocInfo): DocInfo {
    return {
      name: info.name,
      pageCount: info.pageCount,
      pageSizesMm: info.pageSizesMm,
      hasMissingFonts: info.hasMissingFonts,
      encrypted: false,
      outline: flattenOutline(info.outline),
    };
  }

  return {
    kind: 'wasm',

    async open({ name, bytes, password }) {
      let info: RawDocInfo;
      try {
        info = engine.open(name, new Uint8Array(bytes), password);
      } catch (error) {
        throw toPortError(error);
      }
      generation = engine.generation();
      return normalizeInfo(info);
    },

    async tile(key: TileKey) {
      // PNG first: the engine hands over tens of kilobytes and the browser decodes them,
      // instead of copying a megabyte of RGBA into a Uint8ClampedArray per tile.
      const png = engine.tilePng(key.page, key.dpi, key.col, key.row, generation);
      if (!png) throw new PortError('stale tile', 'engine');
      try {
        // Own the buffer: the wasm view points into linear memory.
        const bytes = new Uint8Array(png);
        return await createImageBitmap(new Blob([bytes.buffer], { type: 'image/png' }));
      } catch {
        /* fall through to the RGBA path below */
      }

      const payload = engine.tile(key.page, key.dpi, key.col, key.row, generation);
      if (!payload) throw new PortError('stale tile', 'engine');
      return toBitmap(payload);
    },

    async thumbnail({ page, widthPx }) {
      return toBitmap(engine.thumbnail(page, Math.max(16, Math.round(widthPx))));
    },

    async search(query: string): Promise<SearchHit[]> {
      return engine.search(query).map((hit) => ({
        page: hit.page,
        count: hit.count,
        snippet: '',
        rectsMm: hit.rects
      }));
    },

    async setFonts(fonts: FontFaceInput[]) {
      engine.setFonts(
        fonts.map((font) => ({ name: font.name, bytes: new Uint8Array(font.bytes) }))
      );
    },

    /** Registers faces on the open document and returns the new generation. */
    applyFonts(fonts: FontFaceInput[]): { generation: number; info: DocInfo | null } {
      const result = engine.applyFonts(
        fonts.map((font) => ({ name: font.name, bytes: new Uint8Array(font.bytes) }))
      );
      generation = result.generation;
      // A flow document is laid out again once the faces arrive, so the page list may differ.
      // No document open yet: the faces are remembered for the next open.
      return {
        generation: result.generation,
        info: result.info ? normalizeInfo(result.info) : null,
      };
    },

    async refreshGeneration() {
      generation = engine.generation();
    },

    /** Missing-font names collected while the pages were built. */
    async missingFonts(): Promise<string[]> {
      return Array.from(engine.missingFonts());
    },

    /** The wasm build only has the CPU rasterizer; compaction applies immediately. */
    async setRenderOptions(options: RenderOptionsInput): Promise<RenderOptionsState> {
      generation = engine.setCompactLevel(options.compact);
      return { compact: options.compact, backend: 'cpu' };
    },

    async renderOptions(): Promise<RenderOptionsState> {
      return { compact: 'safe', backend: 'cpu' };
    },

    async hitTest(page: number, xMm: number, yMm: number) {
      const position = engine.hitTest(page, xMm, yMm);
      return position ? { ...position } : null;
    },

    async selection(anchor: TextPosition, focus: TextPosition) {
      const result = engine.selection(anchor, focus);
      return { text: result.text, rects: result.rects };
    },

    async outline() {
      return flattenOutline(engine.outline());
    },

    async attachments(): Promise<AttachmentInfo[]> {
      return engine.attachments().map((item) => ({
        id: item.id,
        name: item.name,
        format: item.format ?? null,
        size: item.size
      }));
    },

    async saveAttachment(id: number, name: string): Promise<boolean> {
      let bytes: Uint8Array;
      try {
        bytes = engine.attachmentBytes(id);
      } catch (error) {
        throw toPortError(error);
      }
      const data = new Uint8Array(bytes.length);
      data.set(bytes);
      const url = URL.createObjectURL(
        new Blob([data.buffer], { type: 'application/octet-stream' })
      );
      try {
        const link = document.createElement('a');
        link.href = url;
        link.download = filenameOf(name);
        link.rel = 'noopener';
        document.body.appendChild(link);
        link.click();
        link.remove();
      } finally {
        // Give the browser time to start the download before revoking the URL.
        window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
      }
      return true;
    },

    async close() {
      engine.close();
      generation = engine.generation();
    }
  };
}
