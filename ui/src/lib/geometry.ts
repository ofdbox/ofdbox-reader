/**
 * View geometry: the TS mirror of `ofdbox-reader-view::geometry` + `tiles`.
 *
 * Rust stays the source of truth for page layout; the UI only needs this
 * arithmetic to place pages and to derive tile keys, so the numbers here are
 * kept identical to the Rust constants and formulas (see
 * `crates/ofdbox-reader-view/src/geometry.rs`).
 */

/** CSS pixels per millimetre at 96 DPI. */
export const PX_PER_MM = 96 / 25.4;

/** Tile edge length in device pixels (`TILE_PX` in Rust). */
export const TILE_PX = 512;

/** Slack reserved by the fit modes so an exact fit does not spawn a scrollbar. */
export const FIT_SLACK = 2;

/** Zoom is clamped to 10%-800%. */
export function clampZoom(zoom: number): number {
  return Number.isFinite(zoom) ? Math.min(8, Math.max(0.1, zoom)) : 1;
}

/** Page size in CSS px at 100% (96 DPI). */
export function actualSize(pageMm: PageSize): PageSize {
  return [pageMm[0] * PX_PER_MM, pageMm[1] * PX_PER_MM];
}

/** Zoom that makes the widest page fill the viewport, leaving the document margins. */
export function fitWidthZoom(viewportWidth: number, pages: PageSize[]): number {
  const widest = pages.reduce((max, page) => Math.max(max, page[0]), 0);
  if (!(widest > 0) || !(viewportWidth > 0)) return 1;
  const available = viewportWidth - contentPadX(viewportWidth) * 2 - FIT_SLACK;
  return clampZoom(available / (widest * PX_PER_MM));
}

/** Render DPI for a zoom factor and device pixel ratio. */
export function dpiForZoom(zoom: number, dpr: number): number {
  const z = clampZoom(zoom);
  const d = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  return 96 * z * d;
}

/**
 * Quantized DPI, the DPI component of a tile key.
 *
 * Quantizing to 24 DPI steps means a small zoom keeps the tiles it already has, instead of
 * re-rendering the whole page for a one-pixel change. The layout uses this same value for the
 * page size, so the grid and the key stay consistent.
 */
export function dpiBucket(dpi: number): number {
  const stepped = Math.round(dpi / 24) * 24;
  return Math.min(8192, Math.max(24, stepped));
}

/** Page size in device pixels (ceil, matching the Rust helper). */
export function pageDeviceSize(pageMm: PageSize, dpi: number): PageSize {
  return [
    Math.max(1, Math.ceil((pageMm[0] * dpi) / 25.4)),
    Math.max(1, Math.ceil((pageMm[1] * dpi) / 25.4)),
  ];
}

/** Tile grid of a page. */
export function tileGrid(device: PageSize): { cols: number; rows: number } {
  return {
    cols: Math.max(1, Math.ceil(device[0] / TILE_PX)),
    rows: Math.max(1, Math.ceil(device[1] / TILE_PX)),
  };
}

/** Pixel size of one tile (edge tiles are smaller than TILE_PX). */
export function tileSize(device: PageSize, col: number, row: number): PageSize {
  return [
    Math.max(1, Math.min(TILE_PX, device[0] - col * TILE_PX)),
    Math.max(1, Math.min(TILE_PX, device[1] - row * TILE_PX)),
  ];
}

/** Gap between stacked pages in continuous mode (matches `PAGE_GAP_PX` in Rust). */
export const PAGE_GAP_CSS = 16;

/**
 * Horizontal margin around the document column.
 *
 * A phone is only about 400 CSS pixels wide, so a fixed 32 px each side took a sixth of the
 * page width; narrow viewports keep a small margin and wider ones keep the roomy one.
 */
export const CONTENT_PAD_X = 32;

/** Horizontal margin for this viewport width. */
export function contentPadX(viewportWidth: number): number {
  if (!(viewportWidth > 0)) return CONTENT_PAD_X;
  if (viewportWidth < 480) return 6;
  if (viewportWidth < 720) return 12;
  return CONTENT_PAD_X;
}

/** Vertical margin above the first and below the last page (`CONTENT_PAD_Y_PX`). */
export const CONTENT_PAD_Y = 16;

/** One page placed in the scrollable document column (CSS px). */
export interface PageLayout {
  page: number;
  x: number;
  y: number;
  w: number;
  h: number;
  /** Tile DPI shared by the page. */
  dpi: number;
  /** Page size in device pixels, for the tile grid. */
  device: PageSize;
}

/**
 * Lay out pages in a centred vertical column, mirroring `DocumentLayout::continuous`.
 *
 * `only` restricts the column to a single page (single-page mode). Page boxes use the device
 * size divided by DPR so tiles land on exact pixels.
 */
export function pageLayouts(
  pageSizes: PageSize[],
  zoom: number,
  dpr: number,
  viewportWidth: number,
  only?: number
): { pages: PageLayout[]; totalWidth: number; totalHeight: number } {
  const dpi = dpiBucket(dpiForZoom(zoom, dpr));
  const indices =
    only === undefined
      ? pageSizes.map((_, index) => index)
      : pageSizes[only]
        ? [only]
        : [];

  const pages: PageLayout[] = [];
  let top = CONTENT_PAD_Y;
  let widest = 0;

  for (const index of indices) {
    const device = pageDeviceSize(pageSizes[index], dpi);
    const w = device[0] / dpr;
    const h = device[1] / dpr;
    widest = Math.max(widest, w);
    pages.push({ page: index, device, dpi, w, h, x: 0, y: top });
    top += h + PAGE_GAP_CSS;
  }

  const padX = contentPadX(viewportWidth);
  const totalWidth = Math.max(viewportWidth, widest + padX * 2);
  for (const page of pages) {
    page.x = padX + Math.max(0, (totalWidth - padX * 2 - page.w) / 2);
  }

  const totalHeight = pages.length
    ? pages[pages.length - 1].y + pages[pages.length - 1].h + CONTENT_PAD_Y
    : CONTENT_PAD_Y * 2;

  return { pages, totalWidth, totalHeight };
}

/** Zoom that fits the page inside both the viewport width and height ("fit page"). */
export function fitPageZoom(viewport: { w: number; h: number }, pages: PageSize[]): number {
  const widest = pages.reduce((max, page) => Math.max(max, page[0]), 0);
  const tallest = pages.reduce((max, page) => Math.max(max, page[1]), 0);
  if (!(widest > 0) || !(tallest > 0) || !(viewport.w > 0) || !(viewport.h > 0)) return 1;
  const availableWidth = viewport.w - contentPadX(viewport.w) * 2 - FIT_SLACK;
  const availableHeight = viewport.h - CONTENT_PAD_Y * 2 - FIT_SLACK;
  return clampZoom(
    Math.min(availableWidth / (widest * PX_PER_MM), availableHeight / (tallest * PX_PER_MM))
  );
}

/** Zoom that fits a two-page spread (both pages plus the gap) inside the viewport width. */
export function fitSpreadZoom(viewportWidth: number, pages: PageSize[]): number {
  const widest = pages.reduce((max, page) => Math.max(max, page[0]), 0);
  if (!(widest > 0) || !(viewportWidth > 0)) return 1;
  const pairWidthMm = widest * 2 + PAGE_GAP_CSS / PX_PER_MM;
  const available = viewportWidth - contentPadX(viewportWidth) * 2 - FIT_SLACK;
  return clampZoom(available / (pairWidthMm * PX_PER_MM));
}

/**
 * Two-page spread: pages are laid out in pairs, side by side and centred as a unit.
 *
 * Mirrors the continuous column otherwise, so page lookup, zoom anchoring and tile mounting
 * behave the same; only the slot positions differ.
 */
export function spreadLayouts(
  pageSizes: PageSize[],
  zoom: number,
  dpr: number,
  viewportWidth: number
): { pages: PageLayout[]; totalWidth: number; totalHeight: number } {
  const dpi = dpiBucket(dpiForZoom(zoom, dpr));
  const pages: PageLayout[] = [];
  if (pageSizes.length === 0) {
    return {
      pages,
      totalWidth: Math.max(viewportWidth, 1),
      totalHeight: CONTENT_PAD_Y * 2
    };
  }

  const sizes = pageSizes.map((page) => {
    const device = pageDeviceSize(page, dpi);
    return { device, w: device[0] / dpr, h: device[1] / dpr };
  });

  let widestPair = 0;
  for (let index = 0; index < sizes.length; index += 2) {
    const left = sizes[index];
    const right = sizes[index + 1];
    widestPair = Math.max(widestPair, right ? left.w + PAGE_GAP_CSS + right.w : left.w);
  }

  const padX = contentPadX(viewportWidth);
  const totalWidth = Math.max(viewportWidth, widestPair + padX * 2);
  let top = CONTENT_PAD_Y;

  for (let index = 0; index < sizes.length; index += 2) {
    const left = sizes[index];
    const right = sizes[index + 1];
    const pairWidth = right ? left.w + PAGE_GAP_CSS + right.w : left.w;
    const pairLeft =
      padX + Math.max(0, (totalWidth - padX * 2 - pairWidth) / 2);
    const pairHeight = Math.max(left.h, right?.h ?? 0);

    pages.push({ page: index, device: left.device, dpi, w: left.w, h: left.h, x: pairLeft, y: top });
    if (right) {
      pages.push({
        page: index + 1,
        device: right.device,
        dpi,
        w: right.w,
        h: right.h,
        x: pairLeft + left.w + PAGE_GAP_CSS,
        y: top
      });
    }
    top += pairHeight + PAGE_GAP_CSS;
  }

  const last = pages[pages.length - 1];
  return { pages, totalWidth, totalHeight: last.y + last.h + CONTENT_PAD_Y };
}

/** Integer CSS boundary of a tile column/row, so neighbours share an edge. */
export function tileBoundary(index: number, dpr: number): number {
  return Math.round((index * TILE_PX) / dpr);
}

/** CSS rect of one tile on its page.
 *
 *  The rect must follow the tile's *real* device size: edge tiles are smaller than
 *  `TILE_PX`, and sizing them from the 512 grid boundary stretches them (up to ~5x at
 *  DPR 1.5), which is what broke the lower half of pages at low zoom.
 */
export function tileRect(
  device: PageSize,
  dpr: number,
  col: number,
  row: number
): { x: number; y: number; w: number; h: number } {
  const [width, height] = tileSize(device, col, row);
  const x = tileBoundary(col, dpr);
  const y = tileBoundary(row, dpr);
  const right = Math.round((col * TILE_PX + width) / dpr);
  const bottom = Math.round((row * TILE_PX + height) / dpr);
  return { x, y, w: Math.max(1, right - x), h: Math.max(1, bottom - y) };
}

export type PageSize = [number, number];

/** Inclusive tile-index range that intersects one page for the current viewport and margin. */
export interface TileWindow {
  firstCol: number;
  lastCol: number;
  firstRow: number;
  lastRow: number;
}

/**
 * Tiles intersecting one page's viewport window.
 *
 * `margin` is in CSS pixels and is applied on every side. A tile that only touches the
 * window boundary is excluded, matching the half-open CSS boxes used by `tileRect`. The
 * old caller added an extra tile on every side on top of its margin; this helper keeps the
 * window bounded while still prefetching the tiles that are about to scroll into view.
 */
export function tileWindowForViewport(
  page: PageLayout,
  scroll: { left: number; top: number },
  viewport: { w: number; h: number },
  dpr: number,
  margin = 0
): TileWindow | null {
  if (!(viewport.w > 0) || !(viewport.h > 0) || !(dpr > 0)) return null;
  const left = scroll.left - margin;
  const top = scroll.top - margin;
  const right = scroll.left + viewport.w + margin;
  const bottom = scroll.top + viewport.h + margin;
  if (page.x + page.w < left || page.x > right || page.y + page.h < top || page.y > bottom) {
    return null;
  }
  const { cols, rows } = tileGrid(page.device);
  const edge = TILE_PX / dpr;
  const firstCol = Math.max(0, Math.floor((left - page.x) / edge));
  const lastCol = Math.min(cols - 1, Math.ceil((right - page.x) / edge) - 1);
  const firstRow = Math.max(0, Math.floor((top - page.y) / edge));
  const lastRow = Math.min(rows - 1, Math.ceil((bottom - page.y) / edge) - 1);
  if (firstCol > lastCol || firstRow > lastRow) return null;
  return { firstCol, lastCol, firstRow, lastRow };
}
