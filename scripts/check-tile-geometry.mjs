// Checks the tile geometry the reader uses to place page canvases.
//
//   node scripts/check-tile-geometry.mjs
//
// The rects come from ui/src/lib/geometry.ts itself (bundled with esbuild), so this cannot
// drift from the implementation. It catches the class of bug that made the lower half of a
// page look wrong at low zoom: edge tiles sized from the 512 grid instead of their real
// device size are stretched several times over.

import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

// esbuild ships with the UI's dev dependencies; resolve it from there.
const uiRequire = createRequire(new URL('../ui/package.json', import.meta.url));
const { build } = uiRequire('esbuild');
const geometryEntry = fileURLToPath(new URL('../ui/src/lib/geometry.ts', import.meta.url));

const bundle = await build({
  entryPoints: [geometryEntry],
  bundle: true,
  format: 'esm',
  platform: 'node',
  write: false,
  logLevel: 'silent'
});
const source = bundle.outputFiles[0].text;
const geometry = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);

const { TILE_PX, dpiBucket, pageDeviceSize, tileGrid, tileRect, tileSize, tileWindowForViewport } =
  geometry;

const PAGES = [
  [210, 297], // A4
  [209.8886744181315, 297.01066063774954], // the 1658-page PDF
  [420, 594], // A2
  [90, 120], // small page
  [594, 841] // A1
];
const DP_RATIOS = [1, 1.25, 1.5, 1.75, 2, 2.5, 3];
const ZOOMS = [0.1, 0.25, 0.43, 0.5, 1, 1.5, 2, 4, 8];

let cases = 0;
let failures = 0;
let worstScale = 0;
let worstRect = 0;
let worstCase = '';

for (const page of PAGES) {
  for (const dpr of DP_RATIOS) {
    for (const zoom of ZOOMS) {
      const dpi = dpiBucket(96 * zoom * dpr);
      const device = pageDeviceSize(page, dpi);
      const { cols, rows } = tileGrid(device);
      const css = { w: device[0] / dpr, h: device[1] / dpr };
      cases += 1;

      for (let row = 0; row < rows; row += 1) {
        for (let col = 0; col < cols; col += 1) {
          const rect = tileRect(device, dpr, col, row);
          const [tileW, tileH] = tileSize(device, col, row);

          // A canvas is drawn at `rect` CSS size with a `tileW × tileH` bitmap. The mismatch
          // must stay within one CSS pixel (a 1-device-pixel edge sliver cannot be expressed
          // more precisely than 1 CSS px); anything larger means a stretched tile.
          const tolerated = dpr + 1;
          const errorX = Math.abs(rect.w * dpr - tileW);
          const errorY = Math.abs(rect.h * dpr - tileH);
          const scaleError = Math.max(errorX, errorY);
          const offsetError = Math.max(
            Math.abs(rect.x * dpr - col * TILE_PX),
            Math.abs(rect.y * dpr - row * TILE_PX)
          );

          if (scaleError > worstScale) {
            worstScale = scaleError;
            worstCase = `page=${page} dpr=${dpr} zoom=${zoom} tile=${col},${row} dx=${errorX.toFixed(1)}px dy=${errorY.toFixed(1)}px`;
          }
          if (offsetError > worstRect) worstRect = offsetError;

          if (rect.w < 1 || rect.h < 1) failures += 1;
          if (scaleError > tolerated) {
            failures += 1;
            console.error(`stretched ${worstCase}`);
          }
          if (rect.x < 0 || rect.y < 0) {
            failures += 1;
            console.error(`negative origin page=${page} dpr=${dpr} tile=${col},${row}`);
          }
          if (rect.x + rect.w > css.w + 1 || rect.y + rect.h > css.h + 1) {
            failures += 1;
            console.error(
              `outside page page=${page} dpr=${dpr} zoom=${zoom} tile=${col},${row} rect=${JSON.stringify(rect)} page=${css.w.toFixed(1)}x${css.h.toFixed(1)}`
            );
          }
        }
      }
    }
  }
}

// --- document column (continuous mode) -----------------------------------------------------

const { pageLayouts, PAGE_GAP_CSS, CONTENT_PAD_Y, dpiForZoom, contentPadX } = geometry;

{
  const sizes = [
    [210, 297],
    [420, 297],
    [210, 297]
  ];
  const column = pageLayouts(sizes, 0.5, 2, 390);
  assertColumn(column.pages.length === 3, `column has 3 pages, got ${column.pages.length}`);
  assertColumn(column.pages[0].y === CONTENT_PAD_Y, `first page at top padding, got ${column.pages[0].y}`);
  for (let index = 1; index < column.pages.length; index += 1) {
    const previous = column.pages[index - 1];
    const page = column.pages[index];
    const expected = previous.y + previous.h + PAGE_GAP_CSS;
    assertColumn(
      Math.abs(page.y - expected) < 0.01,
      `gap before page ${index}: got ${page.y}, want ${expected}`
    );
  }
  const last = column.pages[column.pages.length - 1];
  assertColumn(
    Math.abs(column.totalHeight - (last.y + last.h + CONTENT_PAD_Y)) < 0.01,
    `total height ${column.totalHeight} vs ${last.y + last.h + CONTENT_PAD_Y}`
  );
  const padX = contentPadX(390);
  for (const page of column.pages) {
    const expectedLeft =
      padX + Math.max(0, (column.totalWidth - padX * 2 - page.w) / 2);
    assertColumn(
      Math.abs(page.x - expectedLeft) < 0.01,
      `page ${page.page} centred at ${page.x}, want ${expectedLeft}`
    );
    assertColumn(
      Math.abs(page.y + page.h) <= column.totalHeight,
      `page ${page.page} fits the column`
    );
  }

  const single = pageLayouts(sizes, 0.5, 2, 390, 1);
  assertColumn(single.pages.length === 1 && single.pages[0].page === 1, 'single mode keeps one page');
  assertColumn(
    Math.abs(single.pages[0].dpi - dpiBucket(dpiForZoom(0.5, 2))) < 0.5,
    'column dpi matches the zoom bucket'
  );
}

// --- two-page spread (desktop) --------------------------------------------------------------

{
  const { spreadLayouts, PAGE_GAP_CSS: gap, CONTENT_PAD_Y: padY } = geometry;
  const sizes = [
    [210, 297],
    [210, 297],
    [420, 297],
    [210, 297]
  ];
  const spread = spreadLayouts(sizes, 0.5, 2, 1440);
  assertColumn(spread.pages.length === 4, `spread keeps every page, got ${spread.pages.length}`);
  assertColumn(spread.pages[0].y === padY, `spread starts at the top padding, got ${spread.pages[0].y}`);
  assertColumn(
    Math.abs(spread.pages[1].x - (spread.pages[0].x + spread.pages[0].w + gap)) < 0.01,
    'second page sits right of the first with the gap'
  );
  assertColumn(spread.pages[1].y === spread.pages[0].y, 'a pair shares its top edge');
  const pairHeight = Math.max(spread.pages[0].h, spread.pages[1].h);
  assertColumn(
    Math.abs(spread.pages[2].y - (spread.pages[0].y + pairHeight + gap)) < 0.01,
    'the next pair starts below the taller page'
  );
  // A landscape page next to a portrait one still shares the row; the pair is centred as a unit.
  const pairWidth = spread.pages[2].w + gap + spread.pages[3].w;
  const pairLeft = spread.pages[2].x;
  const pairRight = spread.pages[3].x + spread.pages[3].w;
  assertColumn(
    Math.abs(pairRight - pairLeft - pairWidth) < 0.01,
    'pair width covers both pages and the gap'
  );
  assertColumn(
    Math.abs((pairLeft + pairRight) / 2 - spread.totalWidth / 2) < 0.01,
    'the pair is centred in the column'
  );
}

// --- viewport tile window (bounded zoom requests) -------------------------------------------

{
  const dpr = 3.5;
  const viewport = { w: 347, h: 754 };
  const margin = 64;
  const column = pageLayouts([[210, 297]], 4.74, dpr, viewport.w);
  const page = column.pages[0];
  const scroll = { left: page.x, top: page.y + page.h * 0.42 };
  const window = tileWindowForViewport(page, scroll, viewport, dpr, margin);
  assertColumn(window !== null, 'high zoom has a tile window');
  const cols = window.lastCol - window.firstCol + 1;
  const rows = window.lastRow - window.firstRow + 1;
  assertColumn(cols >= 3 && cols <= 5, `phone high-zoom columns bounded, got ${cols}`);
  assertColumn(rows >= 6 && rows <= 8, `phone high-zoom rows bounded, got ${rows}`);
  assertColumn(cols * rows <= 35, `phone high-zoom window stays bounded, got ${cols * rows}`);

  // Every tile intersecting the expanded viewport must be in the returned window.
  const left = scroll.left - margin;
  const top = scroll.top - margin;
  const right = scroll.left + viewport.w + margin;
  const bottom = scroll.top + viewport.h + margin;
  const { cols: totalCols, rows: totalRows } = tileGrid(page.device);
  for (let row = 0; row < totalRows; row += 1) {
    for (let col = 0; col < totalCols; col += 1) {
      const rect = tileRect(page.device, dpr, col, row);
      const x0 = page.x + rect.x;
      const y0 = page.y + rect.y;
      const intersects = x0 < right && x0 + rect.w > left && y0 < bottom && y0 + rect.h > top;
      const included =
        col >= window.firstCol && col <= window.lastCol && row >= window.firstRow && row <= window.lastRow;
      if (intersects) {
        assertColumn(included, `tile ${col},${row} intersects the viewport window but was omitted`);
      }
    }
  }
  assertColumn(
    tileWindowForViewport(page, { left: -page.w * 2, top: -page.h * 2 }, viewport, dpr, margin) === null,
    'off-screen page has no tile window'
  );
}

function assertColumn(condition, message) {
  if (!condition) {
    console.error(`FAIL: ${message}`);
    process.exit(1);
  }
}

console.log(
  `tile geometry: ${cases} cases, worst canvas/bitmap mismatch ${worstScale.toFixed(1)} device px, worst origin error ${worstRect.toFixed(2)}px`
);
if (worstScale > 0) console.log(`  worst: ${worstCase}`);
if (failures > 0) {
  console.error(`FAILED with ${failures} problem(s)`);
  process.exit(1);
}
console.log('OK');
