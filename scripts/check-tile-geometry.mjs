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

const { TILE_PX, dpiBucket, pageDeviceSize, tileGrid, tileRect, tileSize } = geometry;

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

console.log(
  `tile geometry: ${cases} cases, worst canvas/bitmap mismatch ${worstScale.toFixed(1)} device px, worst origin error ${worstRect.toFixed(2)}px`
);
if (worstScale > 0) console.log(`  worst: ${worstCase}`);
if (failures > 0) {
  console.error(`FAILED with ${failures} problem(s)`);
  process.exit(1);
}
console.log('OK');
