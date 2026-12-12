// Stamps the service worker cache with the hash of the entry chunk emitted by the build.
//
// vite copies ui/public/sw.js verbatim, so without this step every deployment would ship a
// byte-identical worker: the browser would keep the first one it installed, its cache would
// never be replaced, and returning users would stay on the first build forever (and break
// once that build's hashed assets were pruned from the server).
//
// Run after `vite build`: `node ../scripts/stamp-sw.mjs` from ui/, or via `npm run build`.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const dist = fileURLToPath(new URL('../ui/dist/', import.meta.url));
const swPath = `${dist}sw.js`;
const placeholder = "'ofdbox-reader-build'";

const html = readFileSync(`${dist}index.html`, 'utf8');
const match = html.match(/assets\/index-([A-Za-z0-9_-]{4,})\.js/);
if (!match) {
  throw new Error('stamp-sw: could not find the hashed entry chunk in ui/dist/index.html');
}

const sw = readFileSync(swPath, 'utf8');
// A dist from an earlier build may already carry a stamped cache name instead of the
// placeholder (the build does not always copy public/ over it), so accept both shapes.
const cache = `'ofdbox-reader-${match[1]}'`;
const stamped = sw.includes(placeholder)
  ? sw.replace(placeholder, cache)
  : sw.replace(/'ofdbox-reader-[A-Za-z0-9_-]+'/, cache);
if (stamped === sw && !sw.includes(cache)) {
  throw new Error(`stamp-sw: ${swPath} has no cache name to stamp`);
}
writeFileSync(swPath, stamped);
console.log(`stamp-sw: cache ${cache}`);
