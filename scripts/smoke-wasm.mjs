// Smoke test for the wasm engine port.
//
//   node scripts/smoke-wasm.mjs <document>
//
// Requires `pwsh scripts/build-wasm.ps1` (its output lives in ui/src/engine/pkg). Opens the
// document, renders one tile and one thumbnail, runs a search, and prints timings and sizes.

import { readFileSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import init, { Engine } from '../ui/src/engine/pkg/ofdbox_reader_wasm.js';

const path = process.argv[2];
if (!path) {
  console.error('usage: node scripts/smoke-wasm.mjs <document>');
  process.exit(2);
}

const bytes = readFileSync(resolve(path));
const wasm = readFileSync(new URL('../ui/src/engine/pkg/ofdbox_reader_wasm_bg.wasm', import.meta.url));

const t0 = performance.now();
await init({ module_or_path: wasm });
const t1 = performance.now();

const engine = new Engine(32);

// Local faces: DOCX/PPTX/Markdown layout needs them, and OFD/PDF pages without embedded fonts too.
const fontDir = new URL('../ui/public/fonts/', import.meta.url);
const fontNames = ['ofdbox-hei-gb2312.ttf', 'ofdbox-kai-gb2312.ttf', 'ofdbox-song-gb2312.ttf'];
const fonts = fontNames.map((name) => ({
  name,
  bytes: new Uint8Array(readFileSync(new URL(name, fontDir)))
}));
engine.setFonts(fonts);
const t1b = performance.now();

const info = engine.open(basename(path), new Uint8Array(bytes));
const t2 = performance.now();

const generation = engine.generation();
const [pageWidthMm, pageHeightMm] = info.pageSizesMm[0] ?? [0, 0];
const dpi = 96;
const deviceWidth = Math.ceil((pageWidthMm * dpi) / 25.4);
const deviceHeight = Math.ceil((pageHeightMm * dpi) / 25.4);

const tile = engine.tile(0, dpi, 0, 0, generation);
const t3 = performance.now();

const thumb = engine.thumbnail(0, 160);
const outline = engine.outline();
const hits = engine.search('通知');
const stats = engine.stats();
const t4 = performance.now();

const expectedTileWidth = Math.min(512, deviceWidth);
const expectedTileHeight = Math.min(512, deviceHeight);

const report = {
  file: basename(path),
  bytes: bytes.length,
  pageCount: info.pageCount,
  firstPageMm: [pageWidthMm, pageHeightMm],
  hasMissingFonts: info.hasMissingFonts,
  generation,
  tile: tile
    ? {
        width: tile.width,
        height: tile.height,
        rgbaBytes: tile.data.length,
        matchesPageGrid: tile.width === expectedTileWidth && tile.height === expectedTileHeight
      }
    : null,
  thumbnail: thumb ? { width: thumb.width, height: thumb.height } : null,
  outlineTopLevel: outline.length,
  searchPages: hits.length,
  searchRects: hits.reduce((sum, hit) => sum + hit.count, 0),
  stats,
  ms: {
    instantiate: +(t1 - t0).toFixed(1),
    open: +(t2 - t1).toFixed(1),
    firstTile: +(t3 - t2).toFixed(1),
    thumbnailOutlineSearch: +(t4 - t3).toFixed(1)
  }
};

console.log(JSON.stringify(report, null, 2));

const ok =
  report.pageCount > 0 &&
  report.tile !== null &&
  report.tile.matchesPageGrid &&
  report.tile.rgbaBytes === report.tile.width * report.tile.height * 4;

engine.close();
process.exit(ok ? 0 : 1);
