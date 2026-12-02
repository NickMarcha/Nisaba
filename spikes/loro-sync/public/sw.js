// Cache the app shell so the editor loads with no network (data itself is in IndexedDB).
const SHELL = ['/', '/bundle.js', '/sw.js'];
self.addEventListener('install', (e) => e.waitUntil(caches.open('shell-v1').then((c) => c.addAll(SHELL)).then(() => self.skipWaiting())));
self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
self.addEventListener('fetch', (e) => {
  const url = new URL(e.request.url);
  if (url.origin !== location.origin || !SHELL.includes(url.pathname)) return;
  // network first (so rebuilds show up), cache when offline
  e.respondWith(fetch(e.request).then((r) => { const copy = r.clone(); caches.open('shell-v1').then((c) => c.put(url.pathname, copy)); return r; })
    .catch(() => caches.match(url.pathname)));
});
