// Stamps the service worker cache with a content hash of the whole build output.
//
// vite copies ui/public/sw.js verbatim, so without this step every deployment would ship a
// byte-identical worker: the browser would keep the first one it installed, its cache would
// never be replaced, and returning users would stay on the first build forever (and break
// once that build's hashed assets were pruned from the server). Hashing every emitted file
// rather than only the entry chunk also invalidates the cache when static icons or fonts
// change without changing the JavaScript bundle.
//
// Run after `vite build`: `node ../scripts/stamp-sw.mjs` from ui/, or via `npm run build`.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const dist = fileURLToPath(new URL('../ui/dist/', import.meta.url));
const swPath = join(dist, 'sw.js');
const placeholder = "'ofdbox-reader-build'";

function collect(dir) {
  const files = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...collect(path));
    } else if (entry.name !== 'sw.js') {
      files.push(path);
    }
  }
  return files;
}

const files = collect(dist).sort((a, b) => relative(dist, a).localeCompare(relative(dist, b)));
if (files.length === 0) {
  throw new Error('stamp-sw: ui/dist has no build output');
}
const hash = createHash('sha256');
for (const file of files) {
  hash.update(relative(dist, file));
  hash.update('\0');
  hash.update(readFileSync(file));
}
const buildId = hash.digest('base64url').slice(0, 8);

const sw = readFileSync(swPath, 'utf8');
// A dist from an earlier build may already carry a stamped cache name instead of the
// placeholder (the build does not always copy public/ over it), so accept both shapes.
const cache = `'ofdbox-reader-${buildId}'`;
const stamped = sw.includes(placeholder)
  ? sw.replace(placeholder, cache)
  : sw.replace(/'ofdbox-reader-[A-Za-z0-9_-]+'/, cache);
if (stamped === sw && !sw.includes(cache)) {
  throw new Error(`stamp-sw: ${swPath} has no cache name to stamp`);
}
writeFileSync(swPath, stamped);
console.log(`stamp-sw: cache ${cache}`);
