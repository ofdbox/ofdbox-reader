// Checks that a flow document (DOCX, PPTX, Markdown) is laid out again once faces are applied.
//
// The web engine is the same wasm build the browser loads, so running it here proves the
// behaviour without a browser: open the document before any face exists, render a tile, apply
// the bundled faces, render again. A re-layout shows up as a different page count or as more
// ink on the page, because the placeholder metrics (0.8 em ascent, 1.2 em line height, 0.5 em
// per character) are replaced by real ones.
//
//   node scripts/verify-relayout.mjs <document.docx> [report.json]

import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const pkg = new URL('../ui/src/engine/pkg/', import.meta.url);
const glue = await import(new URL('ofdbox_reader_wasm.js', pkg));
await glue.default(readFileSync(new URL('ofdbox_reader_wasm_bg.wasm', pkg)));

if (!process.argv[2]) {
  console.error('usage: node scripts/verify-relayout.mjs <document.docx> [report.json]');
  process.exit(2);
}
const bytes = readFileSync(process.argv[2]);
const name = process.argv[2].split(/[\\/]/).pop() ?? 'document';

const engine = new glue.Engine(32);
const before = engine.open(name, new Uint8Array(bytes));

/** Rough "is there ink on the page" measure over a PNG tile. */
function ink() {
  const png = engine.tilePng(0, 96, 0, 0, engine.generation());
  if (!png) return 0;
  let bright = 0;
  for (const byte of png) if (byte > 200) bright += 1;
  return bright;
}

const facesDir = new URL('../ui/public/fonts/', import.meta.url);
const faces = [
  ['ofdbox-song-gb2312.ttf', ['ofdbox-song', 'SimSun', '宋体']],
  ['ofdbox-hei-gb2312.ttf', ['ofdbox-hei', 'SimHei', '黑体']],
  ['ofdbox-kai-gb2312.ttf', ['ofdbox-kai', 'KaiTi', '楷体']],
  ['ofdbox-mono.ttf', ['ofdbox-mono', 'Courier New', 'Courier']],
].map(([file, aliases]) => ({
  name: aliases.join('\n'),
  bytes: new Uint8Array(readFileSync(new URL(file, facesDir))),
}));

const inkBefore = ink();
const applied = engine.applyFonts(faces);
const inkAfter = ink();

const report = {
  document: name,
  pageCountBefore: before.pageCount,
  pageCountAfter: applied.info.pageCount,
  inkBefore,
  inkAfter,
  relaid: applied.info.pageCount !== before.pageCount || inkAfter !== inkBefore,
};
console.log(JSON.stringify(report));
if (process.argv[3]) writeFileSync(process.argv[3], `${JSON.stringify(report, null, 2)}\n`);
if (!report.relaid) {
  console.error('the document did not change after fonts were applied');
  process.exit(1);
}
