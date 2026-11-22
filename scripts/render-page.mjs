// Renders one page of a document to a PNG through the wasm engine.
//
//   node scripts/render-page.mjs <document> <page> <dpi> <out.png>
//
// Useful for checking rasterization without a browser: the output is RGBA PNG, so it can be
// compared against another DPI or against the desktop app.

import { readFileSync, writeFileSync } from 'node:fs';
import { deflateSync } from 'node:zlib';
import init, { Engine } from 'file:///D:/OFDBox-Workspace/ofdbox-reader/ui/src/engine/pkg/ofdbox_reader_wasm.js';

const [file, pageArg, dpiArg, out] = process.argv.slice(2);
if (!file || !out) {
  console.error('usage: node scripts/render-page.mjs <document> <page> <dpi> <out.png>');
  process.exit(2);
}
const page = Number(pageArg ?? 0);
const dpi = Number(dpiArg ?? 96);

async function main() {
  const wasm = readFileSync(new URL('../ui/src/engine/pkg/ofdbox_reader_wasm_bg.wasm', import.meta.url));
  await init({ module_or_path: wasm });

  const engine = new Engine(32);
  const fontDir = new URL('../ui/public/fonts/', import.meta.url);
  engine.setFonts(
    ['ofdbox-hei-gb2312.ttf', 'ofdbox-kai-gb2312.ttf', 'ofdbox-song-gb2312.ttf'].map((name) => ({
      name,
      bytes: new Uint8Array(readFileSync(new URL(name, fontDir)))
    }))
  );

  const started = performance.now();
  const info = engine.open(file.split(/[\\/]/).pop(), new Uint8Array(readFileSync(file)));
  const opened = performance.now();
  const bitmap = engine.renderPage(page, dpi);
  const rendered = performance.now();

  writeFileSync(out, encodePng(bitmap.width, bitmap.height, bitmap.data));

  console.log(
    JSON.stringify(
      {
        pages: info.pageCount,
        pageMm: info.pageSizesMm[Math.min(page, info.pageSizesMm.length - 1)],
        dpi,
        width: bitmap.width,
        height: bitmap.height,
        out,
        ms: { open: +(opened - started).toFixed(1), render: +(rendered - opened).toFixed(1) }
      },
      null,
      2
    )
  );
}

// --- minimal PNG encoder (RGBA8, filter 0) -------------------------------------------------

const CRC_TABLE = (() => {
  const table = new Int32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c;
  }
  return table;
})();

function crc32(bytes) {
  let c = -1;
  for (let i = 0; i < bytes.length; i += 1) c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

function chunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const payload = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(payload), 0);
  return Buffer.concat([length, payload, crc]);
}

function encodePng(width, height, rgba) {
  const raw = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (width * 4 + 1);
    raw[rowStart] = 0;
    rgba.subarray(y * width * 4, (y + 1) * width * 4).forEach((value, index) => {
      raw[rowStart + 1 + index] = value;
    });
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8; // bit depth
  header[9] = 6; // RGBA
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0))
  ]);
}

await main();
