// Keeps the reader usable offline: the app shell, the wasm engine and the bundled
// CJK fonts are all same-origin, so a cache-first strategy is enough for them.
//
// `CACHE` is a placeholder on purpose: scripts/stamp-sw.mjs replaces it with a hash of
// the build output at build time. Without that, sw.js would be byte-identical across
// releases, so browsers would never install the new worker and would keep serving the
// first index.html - which points at assets that the next deployment prunes.
const CACHE = 'ofdbox-reader-build';

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE).then((cache) => cache.addAll(['./', './index.html', './manifest.webmanifest']))
  );
  self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;

  // Navigations go to the network first: the shell names the hashed chunks, so a stale
  // one is the one thing that must not win. The cache only covers offline loads.
  if (request.mode === 'navigate') {
    event.respondWith(
      fetch(request)
        .then((response) => {
          if (response.ok) {
            const copy = response.clone();
            caches.open(CACHE).then((cache) => cache.put('./index.html', copy));
          }
          return response;
        })
        .catch(() => caches.match(request).then((cached) => cached || caches.match('./index.html')))
    );
    return;
  }

  event.respondWith(
    caches.match(request).then((cached) => {
      if (cached) return cached;
      return fetch(request)
        .then((response) => {
          // Cache hashed assets, the wasm engine and fonts as they are first used.
          if (response.ok && (url.pathname.includes('/assets/') || url.pathname.includes('/fonts/') || url.pathname.includes('/icons/'))) {
            const copy = response.clone();
            caches.open(CACHE).then((cache) => cache.put(request, copy));
          }
          return response;
        })
        .catch(() => caches.match('./index.html'));
    })
  );
});
