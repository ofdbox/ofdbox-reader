/**
 * The contract between the UI and either engine port.
 *
 * Two implementations exist by design: the wasm port (browser, phase 1) and the
 * native Tauri port (phase 3). This module is the only place the UI learns how a
 * document is opened and how a tile is fetched.
 */

import type { PageSize } from './geometry';

/** Rendering tile identity; must stay in sync with `TileKey` in Rust. */
export type CompactLevel = 'off' | 'safe' | 'balanced' | 'aggressive';
export type RasterBackend = 'cpu' | 'gpu';

/** Position in the text layer: page plus text item and character offset. */
export interface TextPosition {
  page: number;
  item: number;
  charOffset: number;
}

/** Highlight rectangles of a selection on one page, in page millimetres. */
export interface SelectionPageRects {
  page: number;
  /** `[x, y, width, height]` */
  rects: [number, number, number, number][];
}

export interface SelectionResult {
  text: string;
  rects: SelectionPageRects[];
}

export interface RenderOptionsInput {
  compact: CompactLevel;
  backend: RasterBackend;
}

export interface RenderOptionsState {
  compact: CompactLevel;
  backend: RasterBackend;
}

export interface TileKey {
  page: number;
  dpi: number;
  col: number;
  row: number;
}

/** A tile request with the CSS rectangle it occupies inside its page box. */
export interface TileSlot {
  key: TileKey;
  /** CSS px inside the page box. */
  x: number;
  y: number;
  w: number;
  h: number;
  /**
   * 0 when the tile intersects the viewport, 1 when it is only in the prefetch margin.
   *
   * Used to fetch what the reader can actually see first: a fast scroll otherwise spends its
   * bandwidth on the rows that are already leaving the screen.
   */
  priority?: 0 | 1;
  /** Distance from the viewport centre in CSS px, to order tiles within a priority. */
  distance?: number;
}

export interface OutlineItem {
  title: string;
  page: number;
  depth: number;
}

/** One embedded file of the open document. */
export interface AttachmentInfo {
  id: number;
  name: string;
  /** MIME type or file extension supplied by the document; null when unknown. */
  format: string | null;
  /** Size in bytes. */
  size: number;
}

export interface SearchHit {
  page: number;
  snippet: string;
  /** Number of matches on that page. */
  count: number;
  /** Highlight rectangles in page millimetres: [x, y, w, h]. */
  rectsMm: [number, number, number, number][];
}

export interface DocInfo {
  name: string;
  /**
   * Path to remember for reopening. Android picker URIs are copied into app storage,
   * because the grant does not survive a process restart.
   */
  path?: string;
  pageCount: number;
  pageSizesMm: PageSize[];
  outline: OutlineItem[];
  hasMissingFonts: boolean;
  encrypted: boolean;
}

export interface OpenInput {
  name: string;
  bytes: ArrayBuffer;
  password?: string;
}

export interface ThumbnailInput {
  page: number;
  /** Target width in CSS px; the port picks the DPI. */
  widthPx: number;
}

/** A local font program the engine can use for pages that do not embed their faces. */
export interface FontFaceInput {
  /** File name the document refers to (also used as the family hint). */
  name: string;
  /** Font program bytes (TTF/OTF/TTC). */
  bytes: ArrayBuffer;
}

/**
 * Engine port. Every method that touches the document resolves asynchronously so
 * the native (IPC) and worker (wasm) implementations behave the same.
 */
export interface ReaderPort {
  readonly kind: 'wasm' | 'native' | 'mock';
  open(input: OpenInput): Promise<DocInfo>;
  /**
   * Open a document by filesystem path (native shells only; the browser has no path).
   * Implementations that provide it let the home screen use the native file dialog.
   */
  openPath?(path: string, password?: string, persisted?: boolean): Promise<DocInfo>;
  /**
   * Drops the copies the shell keeps so recent documents stay reopenable.
   * Native shells only; the browser has nothing to clean up.
   */
  clearOpenedCache?(): Promise<void>;
  /** Text position at a page point (millimetres); null when there is no text there. */
  hitTest?(page: number, xMm: number, yMm: number): Promise<TextPosition | null>;
  /** Selected text and the rectangles to highlight between two positions. */
  selection?(anchor: TextPosition, focus: TextPosition): Promise<SelectionResult>;
  /**
   * Streaming search: receives one batch per matching page as the scan progresses, so a long
   * document lists its first hits immediately instead of blocking for tens of seconds.
   */
  cancelSearch?(): void | Promise<void>;
  searchStream?(
    query: string,
    onBatch: (hits: SearchHit[], page: number, pageCount: number) => void
  ): Promise<void>;
  /**
   * Apply scene compaction and rasterizer backend. Compaction takes effect immediately and the
   * caller must reload its tiles; the backend applies to the next document.
   */
  setRenderOptions?(options: RenderOptionsInput): Promise<RenderOptionsState>;
  /** Current render settings, when the port exposes them. */
  renderOptions?(): Promise<RenderOptionsState>;
  /** Render one tile; the returned bitmap is owned by the caller. */
  tile(key: TileKey): Promise<ImageBitmap>;
  /**
   * URL of the tile as an image, for shells that can serve it.
   *
   * Lets the WebView load a tile with an `<img>` element instead of decoding a blob and
   * painting it into a canvas: no JS side copy, and the browser image cache replaces the
   * manual bitmap cache.
   */
  tileUrl?(key: TileKey): string;
  /**
   * Registers faces on the already-open document and returns the new generation.
   *
   * Lets the reader add a font once it arrives instead of reopening the document.
   */
  applyFonts?(faces: FontFaceInput[]): { generation: number; info: DocInfo | null };

  /** Refreshes the shell generation after a stale response. */
  refreshGeneration?(): Promise<void>;
  /**
   * Names of the fonts that built pages reported as missing.
   *
   * Fills up as pages are built, so poll it after the first page arrives.
   * Implementations without a diagnostic surface omit it.
   */
  missingFonts?(): Promise<string[]>;
  thumbnail(input: ThumbnailInput): Promise<ImageBitmap>;
  search(query: string): Promise<SearchHit[]>;
  outline(): Promise<OutlineItem[]>;
  /** Embedded files of the open document. */
  attachments(): Promise<AttachmentInfo[]>;
  /**
   * Read one attachment and hand it to the user: a browser download in wasm, a save
   * dialog plus a native write in Tauri. Resolves false when the save is cancelled.
   */
  saveAttachment(id: number, name: string): Promise<boolean>;
  /**
   * Register local font faces; applied to the next `open` because DOCX/PPTX/Markdown layout
   * happens at open time. Implementations without local fonts omit it.
   */
  setFonts?(fonts: FontFaceInput[]): Promise<void>;
  /** Release the document; later calls are no-ops until the next `open`. */
  close(): Promise<void>;
}

/** Errors surfaced to the UI as text. */
export class PortError extends Error {
  constructor(
    message: string,
    readonly code: 'password' | 'password-invalid' | 'format' | 'engine' | 'unsupported'
  ) {
    super(message);
    this.name = 'PortError';
  }
}

/** Whether an error means the document needs a (different) password. */
export function isPasswordError(error: unknown): error is PortError {
  return (
    error instanceof PortError && (error.code === 'password' || error.code === 'password-invalid')
  );
}
