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

/** Zoom that makes the widest page fill the viewport. */
export function fitWidthZoom(viewportWidth: number, pages: PageSize[]): number {
  const widest = pages.reduce((max, page) => Math.max(max, page[0]), 0);
  if (!(widest > 0) || !(viewportWidth > 0)) return 1;
  return Math.max(0.1, Math.min(8, (viewportWidth - FIT_SLACK) / (widest * PX_PER_MM)));
}

/** Render DPI for a zoom factor and device pixel ratio. */
export function dpiForZoom(zoom: number, dpr: number): number {
  const z = clampZoom(zoom);
  const d = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  return 96 * z * d;
}

/** Quantized DPI, the DPI component of a tile key. */
export function dpiBucket(dpi: number): number {
  return Math.min(8192, Math.max(1, Math.round(dpi)));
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
